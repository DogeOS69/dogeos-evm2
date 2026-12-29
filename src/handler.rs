//! DogeOS transaction admission, fee charging, and settlement.

use core::fmt;

use alloy_consensus::{Transaction, TxEip1559, TxEip2930, TxLegacy};
use alloy_eips::eip2930::AccessList;
use alloy_primitives::{Address, Bytes, TxKind, U256};
use evm2::{
    EvmFeatures, TxResult, Version,
    env::TxEnvExt,
    ethereum::{self, LazyTxEip7702, eip7702::eip7702_authorization_gas},
    evm::handler::GasSettlement,
    interpreter::{GasTracker, InstrStop, MessageResult},
    registry::{HandlerError, HandlerResult, TxRegistry, TxRequest, handler},
    version::GasId,
};

use crate::{
    DogeOSEnvelope, DogeOSSpecId, DogeOSTxEnv, DogeOSTypes, L1_MESSAGE_TYPE, L1FeeInputs,
    L1Message, SYSTEM_ADDRESS,
    builder::DogeOSHost,
    l1block::{L1BlockInfo, L1FeeError},
};

/// DogeOS transaction errors carried by the evm2 external handler error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DogeOSTxError {
    MissingPrevrandao,
    Eip7702NotSupported,
    OverflowPayment,
    MissingRlpBytes,
    L1Fee(L1FeeError),
}

impl fmt::Display for DogeOSTxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingPrevrandao => f.write_str("prevrandao is missing from the block header"),
            Self::Eip7702NotSupported => f.write_str("EIP-7702 transactions activate at Euclid"),
            Self::OverflowPayment => f.write_str("maximum transaction payment overflows"),
            Self::MissingRlpBytes => f.write_str("missing signed transaction encoding for L1 fee"),
            Self::L1Fee(err) => write!(f, "could not calculate the L1 fee: {err}"),
        }
    }
}

impl core::error::Error for DogeOSTxError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::L1Fee(err) => Some(err),
            _ => None,
        }
    }
}

impl From<DogeOSTxError> for HandlerError {
    fn from(error: DogeOSTxError) -> Self {
        Self::external(error)
    }
}

type Request<'a, 'db, T> = TxRequest<'a, 'db, DogeOSTypes, T>;

pub(crate) fn registry() -> TxRegistry<DogeOSTypes, TxResult<DogeOSTypes>> {
    TxRegistry::new()
        .with_handler(
            0,
            |tx| match &tx.envelope {
                DogeOSEnvelope::Legacy(tx) => Some(tx),
                _ => None,
            },
            handler(prepare_regular::<TxLegacy>, execute_regular::<TxLegacy>),
        )
        .with_handler(
            1,
            |tx| match &tx.envelope {
                DogeOSEnvelope::Eip2930(tx) => Some(tx),
                _ => None,
            },
            handler(prepare_regular::<TxEip2930>, execute_regular::<TxEip2930>),
        )
        .with_handler(
            2,
            |tx| match &tx.envelope {
                DogeOSEnvelope::Eip1559(tx) => Some(tx),
                _ => None,
            },
            handler(prepare_regular::<TxEip1559>, execute_regular::<TxEip1559>),
        )
        .with_handler(
            4,
            |tx| match &tx.envelope {
                DogeOSEnvelope::Eip7702(tx) => Some(tx),
                _ => None,
            },
            handler(
                prepare_regular::<LazyTxEip7702>,
                execute_regular::<LazyTxEip7702>,
            ),
        )
        .with_handler(
            6,
            |tx| match &tx.envelope {
                DogeOSEnvelope::Eip8141(tx) => Some(tx),
                _ => None,
            },
            ethereum::eip8141::FrameHandler::<DogeOSFrameHooks>::new(),
        )
        .with_handler(
            L1_MESSAGE_TYPE,
            |tx| match &tx.envelope {
                DogeOSEnvelope::L1Message(tx) => Some(tx),
                _ => None,
            },
            handler(prepare_l1_message, execute_l1_message),
        )
}

struct Prepared {
    caller: Address,
    nonce: u64,
    intrinsic: u64,
    floor: u64,
    gas_price: u128,
    l1_fee: U256,
    authorization_list_len: usize,
}

fn prepare_regular<T: Transaction>(req: &mut Request<'_, '_, T>) -> HandlerResult<Prepared> {
    let host = &mut *req.host;
    let tx = *req.tx.inner();
    let caller = req.tx.signer();
    let spec = host.config_spec_id();
    let version = *host.version();
    // RPC fee suppression covers both native execution gas and the DogeOS L1 data fee.
    let pays_l1_fee = version.feature(EvmFeatures::FEE_CHARGE) && caller != SYSTEM_ADDRESS;

    validate_header(host)?;
    ethereum::validate_chain_id(&version, tx.chain_id(), tx.ty() == 0)?;
    ethereum::validate_tx_gas_limit_cap(&version, tx.gas_limit())?;

    let authorizations = tx.authorization_list();
    if authorizations.is_some() && !spec.enables(DogeOSSpecId::EUCLID) {
        return Err(DogeOSTxError::Eip7702NotSupported.into());
    }

    let max_price = tx.max_fee_per_gas();
    let base_fee = host.block().basefee;
    let gas_price = if let Some(priority) = tx.max_priority_fee_per_gas() {
        ethereum::validate_priority_fee(&version, U256::from(max_price), U256::from(priority))?;
        let base_fee = u128::try_from(base_fee).unwrap_or(u128::MAX);
        max_price.min(base_fee.saturating_add(priority))
    } else {
        max_price
    };
    ethereum::validate_gas_price(&version, U256::from(gas_price), base_fee)?;
    if authorizations.is_some_and(<[_]>::is_empty) {
        return Err(HandlerError::EmptyAuthorizationList);
    }

    let (intrinsic, floor) = validate_gas(
        host,
        caller,
        tx.kind(),
        tx.input(),
        tx.value(),
        tx.gas_limit(),
        tx.access_list(),
        authorizations.map_or(0, <[_]>::len),
    )?;

    if pays_l1_fee {
        let info = L1BlockInfo::try_fetch_from_state(host.state_mut(), spec)?;
        host.ext_mut().l1_block_info = info;
    }

    // TsukiV2 checks against the original balance before ordinary sender checks or deductions.
    let combined_check = pays_l1_fee && spec.enables(DogeOSSpecId::TSUKI_V2);
    let mut l1_fee = U256::ZERO;
    if combined_check {
        let balance = {
            let mut account = host.state_mut().account(&caller)?;
            account.warm();
            account.balance()
        };
        l1_fee = l1_cost(host, &req.envelope.l1_fee)?;
        if version.feature(EvmFeatures::BALANCE_CHECK) {
            let required = max_spending(tx.gas_limit(), max_price, tx.value())?
                .checked_add(l1_fee)
                .ok_or(DogeOSTxError::OverflowPayment)?;
            require_funds(balance, required)?;
        }
    }

    let nonce = {
        let mut account = host.state_mut().account(&caller)?;
        account.warm();
        let code = account.load_code()?;
        check_sender_code(&version, &code)?;
        let nonce = account.nonce();
        if version.feature(EvmFeatures::NONCE_CHECK) && tx.nonce() != nonce {
            return Err(HandlerError::InvalidNonce {
                expected: nonce,
                got: tx.nonce(),
            });
        }

        // Match native evm2: validation and an explicitly enabled balance top-up are independent
        // of fee charging. In particular eth_call disables both fees and top-ups.
        if version.feature(EvmFeatures::BALANCE_CHECK) {
            require_funds(
                account.balance(),
                max_spending(tx.gas_limit(), max_price, tx.value())?,
            )?;
        } else if version.feature(EvmFeatures::BALANCE_TOP_UP) {
            let balance =
                account
                    .balance()
                    .max(max_spending(tx.gas_limit(), max_price, tx.value())?);
            account.set_balance(balance);
        }

        if version.feature(EvmFeatures::FEE_CHARGE) {
            // The source computes gas in u128 before adding the value to the spending limit.
            let upfront_gas = max_spending(tx.gas_limit(), gas_price, tx.value())? - tx.value();
            let balance = account.balance().saturating_sub(upfront_gas);
            account.set_balance(balance);
        } else {
            account.touch();
        }
        // CREATE mutates the nonce only after checking that it can transfer the value.
        if tx.kind().is_call() {
            account.bump_nonce();
        }
        nonce
    };

    if pays_l1_fee {
        if !combined_check {
            l1_fee = l1_cost(host, &req.envelope.l1_fee)?;
        }
        let mut account = host.state_mut().account(&caller)?;
        if version.feature(EvmFeatures::BALANCE_CHECK) {
            require_funds(account.balance(), l1_fee)?;
        } else if version.feature(EvmFeatures::BALANCE_TOP_UP) {
            // Extend the native max-payment top-up by the additional L1 fee, leaving the same
            // value and max-vs-effective gas-price reserve after both charges.
            let reserve = max_spending(tx.gas_limit(), max_price - gas_price, tx.value())?
                .checked_add(l1_fee)
                .ok_or(DogeOSTxError::OverflowPayment)?;
            let balance = account.balance().max(reserve);
            account.set_balance(balance);
        }
        let balance = account.balance().saturating_sub(l1_fee);
        account.set_balance(balance);
    }

    warm_transaction(host, tx.kind(), tx.access_list());
    Ok(Prepared {
        caller,
        nonce,
        intrinsic,
        floor,
        gas_price,
        l1_fee,
        authorization_list_len: authorizations.map_or(0, <[_]>::len),
    })
}

fn prepare_l1_message(req: &mut Request<'_, '_, L1Message>) -> HandlerResult<Prepared> {
    let host = &mut *req.host;
    let tx = *req.tx.inner();
    let caller = req.tx.signer();
    let version = *host.version();

    validate_header(host)?;
    ethereum::validate_chain_id(&version, tx.chain_id, true)?;
    // The L1 message is exempt from the Tsuki transaction cap. The calldata floor still applies
    // during admission, including at and after Feynman.
    let (intrinsic, _) = validate_gas(
        host,
        caller,
        tx.to,
        &tx.input,
        tx.value,
        tx.gas_limit,
        Some(&tx.access_list),
        0,
    )?;

    let check_balance = !host.config_spec_id().enables(DogeOSSpecId::EUCLID);
    let nonce = {
        let mut account = host.state_mut().account(&caller)?;
        account.warm();
        let code = account.load_code()?;
        if check_balance {
            require_funds(account.balance(), tx.value)?;
        }
        check_sender_code(&version, &code)?;
        let nonce = account.nonce();
        if tx.to.is_call() {
            account.bump_nonce();
        }
        account.touch();
        nonce
    };

    warm_transaction(host, tx.to, Some(&tx.access_list));
    // L1 messages carry their remaining execution gas back without either kind of refund or
    // the floor adjustment, and perform no monetary settlement.
    Ok(Prepared {
        caller,
        nonce,
        intrinsic,
        floor: 0,
        gas_price: 0,
        l1_fee: U256::ZERO,
        authorization_list_len: 0,
    })
}

fn validate_header(host: &DogeOSHost<'_>) -> HandlerResult<()> {
    if !host.block().ext.prevrandao_present {
        return Err(DogeOSTxError::MissingPrevrandao.into());
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn validate_gas(
    host: &DogeOSHost<'_>,
    caller: Address,
    to: TxKind,
    input: &Bytes,
    value: U256,
    gas_limit: u64,
    access_list: Option<&AccessList>,
    authorizations: usize,
) -> HandlerResult<(u64, u64)> {
    let version = host.version();
    ethereum::validate_block_gas_limit(version, gas_limit, host.block().gas_limit)?;
    ethereum::validate_create_initcode(version, to, input)?;
    let (accounts, keys) = access_list.map_or((0, 0), ethereum::access_list_counts);
    let (intrinsic, floor) =
        ethereum::intrinsic_and_floor_gas(version, caller, to, input, accounts, keys, value);
    let intrinsic = intrinsic + eip7702_authorization_gas(version, authorizations);
    ethereum::validate_intrinsic_gas(gas_limit, intrinsic, 0)?;
    ethereum::validate_floor_gas(gas_limit, floor)?;
    Ok((intrinsic, floor))
}

fn check_sender_code(version: &Version, code: &evm2::bytecode::Bytecode) -> HandlerResult<()> {
    if version.feature(EvmFeatures::EIP3607)
        && !code.is_empty()
        && (!code.is_eip7702()
            || (version.feature(EvmFeatures::EIP7851) && code.is_ecdsa_disabled()))
    {
        return Err(HandlerError::RejectCallerWithCode);
    }
    Ok(())
}

fn max_spending(gas_limit: u64, gas_price: u128, value: U256) -> HandlerResult<U256> {
    u128::from(gas_limit)
        .checked_mul(gas_price)
        .and_then(|gas| U256::from(gas).checked_add(value))
        .ok_or_else(|| DogeOSTxError::OverflowPayment.into())
}

fn require_funds(balance: U256, fee: U256) -> HandlerResult<()> {
    if balance < fee {
        return Err(HandlerError::InsufficientFunds { fee, balance });
    }
    Ok(())
}

fn l1_cost(host: &DogeOSHost<'_>, inputs: &L1FeeInputs) -> HandlerResult<U256> {
    let encoded = inputs
        .rlp_bytes
        .as_deref()
        .ok_or(DogeOSTxError::MissingRlpBytes)?;
    Ok(host
        .ext()
        .l1_block_info
        .try_calculate_tx_l1_cost(
            encoded,
            host.config_spec_id(),
            inputs.compression_ratio,
            inputs.compressed_size,
        )
        .map_err(DogeOSTxError::L1Fee)?)
}

fn warm_transaction(host: &mut DogeOSHost<'_>, to: TxKind, access_list: Option<&AccessList>) {
    host.ext_mut().prewarmed_spec = Some(host.config_spec_id());
    ethereum::warm_base_accounts(host, to);
    if let Some(access_list) = access_list {
        ethereum::warm_access_list(host, access_list);
    }
}

fn execute_regular<T: Transaction>(
    req: Request<'_, '_, T>,
    prepared: Prepared,
) -> HandlerResult<TxResult<DogeOSTypes>> {
    let tx = *req.tx.inner();
    let host = req.host;
    let authorization_refund = if let DogeOSEnvelope::Eip7702(tx) = &req.envelope.envelope {
        apply_authorizations(host, tx)?
    } else {
        0
    };
    let mut gas = execute(
        host,
        &prepared,
        tx.kind(),
        tx.input(),
        tx.value(),
        tx.gas_limit(),
        req.envelope.l1_fee.clone(),
        authorization_refund,
    )?;

    // Authorizations precede the call checkpoint and contribute a refund even when the call fails.
    gas.result.gas.record_refund(authorization_refund as i64);
    let result = ethereum::finalize_gas(host, gas)?;
    if !host.feature(EvmFeatures::FEE_CHARGE) {
        return Ok(result);
    }
    let used = result.tx_gas_used();
    let refund = U256::from(
        prepared
            .gas_price
            .saturating_mul(u128::from(tx.gas_limit() - used)),
    );
    let reward = U256::from(prepared.gas_price)
        .saturating_mul(U256::from(used))
        .saturating_add(prepared.l1_fee);
    credit(host, prepared.caller, refund)?;
    credit(host, host.block().beneficiary, reward)?;
    Ok(result)
}

fn execute_l1_message(
    req: Request<'_, '_, L1Message>,
    prepared: Prepared,
) -> HandlerResult<TxResult<DogeOSTypes>> {
    let tx = *req.tx.inner();
    let mut gas = execute(
        req.host,
        &prepared,
        tx.to,
        &tx.input,
        tx.value,
        tx.gas_limit,
        L1FeeInputs::default(),
        0,
    )?;
    gas.result.gas.set_refunded(0);
    ethereum::finalize_gas(req.host, gas)
}

#[allow(clippy::too_many_arguments)]
fn execute(
    host: &mut DogeOSHost<'_>,
    prepared: &Prepared,
    to: TxKind,
    input: &Bytes,
    value: U256,
    gas_limit: u64,
    l1_fee_inputs: L1FeeInputs,
    authorization_refund: u64,
) -> HandlerResult<GasSettlement<DogeOSTypes>> {
    let caller = prepared.caller;
    let gas_price = U256::from(prepared.gas_price);
    *host.tx_env_mut() = TxEnvExt {
        origin: caller,
        gas_price,
        chain_id: U256::from(host.version().chain_id),
        ext: DogeOSTxEnv {
            l1_fee_inputs,
            authorization_list_len: prepared.authorization_list_len,
            authorization_refund,
        },
        ..TxEnvExt::default()
    };

    let execution_limit = gas_limit - prepared.intrinsic;
    let mut tracker = GasTracker::new(execution_limit);
    // evm2 expects top-level CREATE to receive the pre-bump nonce in its message while the
    // journal has the post-bump nonce. The source checks funds first and treats bump overflow
    // as an early successful return without deployment.
    let create_nonce_overflow = if to.is_create() {
        let mut account = host.state_mut().account(&caller)?;
        account.balance() >= value && !account.bump_nonce()
    } else {
        false
    };
    let result = if create_nonce_overflow {
        let mut frame = ethereum::halted_initial_frame(
            host,
            caller,
            prepared.nonce,
            to,
            input,
            value,
            &tracker,
        );
        frame.message.ext.pre_halted = true;
        let mut result = host.execute_halted_message(
            &mut frame.message,
            MessageResult::<DogeOSTypes> {
                stop: InstrStop::Return,
                gas: tracker,
                ..Default::default()
            },
        )?;
        ethereum::settle_initial_frame_gas(&mut tracker, &mut result, 0);
        result
    } else {
        let frame = ethereum::prepare_initial_frame(
            host,
            caller,
            prepared.nonce,
            to,
            input,
            value,
            &mut tracker,
        )?;
        ethereum::execute_initial_frame(host, frame, &mut tracker, execution_limit, 0)?
    };
    Ok(GasSettlement {
        caller,
        gas_price,
        gas_limit,
        floor_gas: prepared.floor,
        intrinsic_gas_required: prepared.intrinsic,
        initial_state_gas: 0,
        result,
    })
}

fn apply_authorizations(host: &mut DogeOSHost<'_>, tx: &LazyTxEip7702) -> HandlerResult<u64> {
    let chain_id = U256::from(host.version().chain_id);
    let host_version_is_kasei = host.feature(EvmFeatures::EIP7851);
    let mut refunded_accounts = 0;
    for authorization in tx.authorizations() {
        let id = authorization.chain_id();
        if (!id.is_zero() && *id != chain_id) || authorization.nonce() == u64::MAX {
            continue;
        }
        let Some(authority) = authorization.authority() else {
            continue;
        };
        let mut account = host.state_mut().account(&authority)?;
        account.warm();
        let code = account.load_code()?;
        if (!code.is_empty() && !code.is_eip7702())
            || (host_version_is_kasei && code.is_ecdsa_disabled())
            || account.nonce() != authorization.nonce()
        {
            continue;
        }
        if account.exists() || account.is_touched() {
            refunded_accounts += 1;
        }
        account.set_delegation(*authorization.address());
    }
    Ok(refunded_accounts * host.version().gas_params.get(GasId::TxEip7702AuthRefund))
}

fn credit(host: &mut DogeOSHost<'_>, address: Address, value: U256) -> HandlerResult<()> {
    let mut account = host.state_mut().account(&address)?;
    account.warm();
    account.touch();
    // The source's balance increment leaves the balance intact on overflow.
    if let Some(balance) = account.balance().checked_add(value) {
        account.set_balance(balance);
    }
    Ok(())
}

/// Keeps native frame authorization and escrow while applying DogeOS DA and beneficiary rules.
struct DogeOSFrameHooks;

impl evm2::evm::handler::TxHandlerHooks<DogeOSTypes> for DogeOSFrameHooks {
    fn frame_additional_fee(
        host: &mut DogeOSHost<'_>,
        envelope: &crate::DogeOSTransaction,
    ) -> HandlerResult<U256> {
        validate_header(host)?;
        // This is a fee-paying transaction even if its sender is the L1 system address: the
        // frame payer is authenticated by execution, not by the recovered-envelope metadata.
        if !host.feature(EvmFeatures::FEE_CHARGE) {
            return Ok(U256::ZERO);
        }
        let spec = host.config_spec_id();
        let info = L1BlockInfo::try_fetch_from_state(host.state_mut(), spec)?;
        host.ext_mut().l1_block_info = info;
        l1_cost(host, &envelope.l1_fee)
    }

    fn settle_frame_transaction(
        host: &mut DogeOSHost<'_>,
        envelope: &crate::DogeOSTransaction,
        prepared: &ethereum::eip8141::PreparedFrameTx,
        result: TxResult<DogeOSTypes>,
    ) -> HandlerResult<TxResult<DogeOSTypes>> {
        let base_fee = host
            .block()
            .basefee
            .saturating_mul(U256::from(result.tx_gas_used()));
        let result = evm2::evm::handler::DefaultTxHandlerHooks::settle_frame_transaction(
            host, envelope, prepared, result,
        )?;
        host.tx_env_mut().ext.l1_fee_inputs = envelope.l1_fee.clone();
        // DogeOS pays the full execution charge to the beneficiary, including base fee.
        if host.feature(EvmFeatures::FEE_CHARGE) {
            // Unfunded RPC simulations can collect less than the DA fee.
            let gas_budget = result
                .frame
                .as_ref()
                .unwrap()
                .precharge
                .saturating_sub(prepared.additional_fee);
            credit(host, host.block().beneficiary, base_fee.min(gas_budget))?;
        }
        Ok(result)
    }
}
