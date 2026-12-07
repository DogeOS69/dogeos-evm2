use alloy_eips::{
    eip2930::{AccessList, AccessListItem},
    eip7702::{Authorization, SignedAuthorization},
};
use dogeos_evm2::{
    DogeOSEnvelope, DogeOSEvm, DogeOSTransaction, DogeOSTxError, DogeOSTypes, L1FeeInputs,
    L1Message, Recovered, TxEip1559, TxEip2930, TxEip7702, TxLegacy,
    evm2::{
        Inspector, InspectorConfig, TxResult,
        ethereum::LazyTxEip7702,
        interpreter::{InstrStop, Interpreter, Message, MessageResult},
        registry::HandlerError,
    },
    primitives::{TxKind, U256, hex},
};
use serde_json::{Value, json};

use crate::{Result, address, bytes, hash, protocol as wire, word, world};

pub fn transact(evm: &mut DogeOSEvm<'_>, tx: wire::Tx) -> Result<Value> {
    let gas_limit = tx.gas_limit;
    let tx = envelope(tx)?;
    let mut gas = FirstFrameGas::default();
    let mut response = match evm.transact_with_inspector(&tx, &mut gas) {
        Ok(executed) => {
            // DogeOS forwards the entire gas budget remaining after intrinsic charges to the
            // first frame. Observing it includes the authorization charge without recalculating it.
            let intrinsic = gas
                .0
                .and_then(|frame_limit| gas_limit.checked_sub(frame_limit))
                .ok_or("invalid or missing initial frame gas limit")?;
            let response = tx_result(executed.result(), intrinsic)?;
            // The executed handle contains EIP-161 finalized state, including transaction-level
            // writes that survive a revert or halt. Handler errors never reach this commit.
            let _ = executed.commit();
            response
        }
        Err(error) => tx_error(error)?,
    };
    response["state"] = serde_json::to_value(world(evm)?)?;
    Ok(response)
}

fn envelope(tx: wire::Tx) -> Result<Recovered<DogeOSTransaction>> {
    let caller = address(&tx.caller)?;
    let to = tx.to.as_deref().map(address).transpose()?.into();
    let nonce = tx.nonce;
    let gas_limit = tx.gas_limit;
    let gas_price = word(&tx.gas_price)?.try_into()?;
    let priority = tx.priority_fee.as_deref().map(word).transpose()?;
    let priority = priority.map(u128::try_from).transpose()?;
    let value = word(&tx.value)?;
    let input = bytes(&tx.data)?;
    let access_list = AccessList(
        tx.access_list
            .into_iter()
            .map(|entry| {
                Ok(AccessListItem {
                    address: address(&entry.address)?,
                    storage_keys: entry
                        .slots
                        .iter()
                        .map(|slot| hash(slot))
                        .collect::<Result<_>>()?,
                })
            })
            .collect::<Result<_>>()?,
    );
    let required_chain_id = || tx.chain_id.ok_or("evm2 typed envelope requires a chain ID");
    if !matches!(tx.tx_type, wire::TxType::SetCode) && !tx.authorizations.is_empty() {
        return Err("authorizations require set_code".into());
    }
    let payload = match tx.tx_type {
        wire::TxType::Legacy => {
            if !access_list.is_empty() {
                return Err("legacy transactions cannot carry an access list".into());
            }
            DogeOSEnvelope::Legacy(TxLegacy {
                chain_id: tx.chain_id,
                nonce,
                gas_price,
                gas_limit,
                to,
                value,
                input,
            })
        }
        wire::TxType::AccessList => DogeOSEnvelope::Eip2930(TxEip2930 {
            chain_id: required_chain_id()?,
            nonce,
            gas_price,
            gas_limit,
            to,
            value,
            access_list,
            input,
        }),
        wire::TxType::DynamicFee => DogeOSEnvelope::Eip1559(TxEip1559 {
            chain_id: required_chain_id()?,
            nonce,
            max_fee_per_gas: gas_price,
            max_priority_fee_per_gas: priority.ok_or("dynamic_fee requires priority_fee")?,
            gas_limit,
            to,
            value,
            access_list,
            input,
        }),
        wire::TxType::SetCode => {
            let TxKind::Call(to) = to else {
                return Err("set_code requires a call destination".into());
            };
            let mut authorization_list = Vec::with_capacity(tx.authorizations.len());
            let mut authorities = Vec::with_capacity(tx.authorizations.len());
            for auth in tx.authorizations {
                let authorization = Authorization {
                    chain_id: word(&auth.chain_id)?,
                    address: address(&auth.delegate)?,
                    nonce: auth.nonce,
                };
                // The cached authority is used directly. Signature fields are placeholders
                // because v1 provides recovery results instead of signatures.
                authorization_list.push(SignedAuthorization::new_unchecked(
                    authorization,
                    0,
                    U256::ZERO,
                    U256::ZERO,
                ));
                authorities.push(auth.authority.as_deref().map(address).transpose()?);
            }
            DogeOSEnvelope::Eip7702(LazyTxEip7702::from_cached_recovered_authorizations(
                TxEip7702 {
                    chain_id: required_chain_id()?,
                    nonce,
                    max_fee_per_gas: gas_price,
                    max_priority_fee_per_gas: priority.ok_or("set_code requires priority_fee")?,
                    gas_limit,
                    to,
                    value,
                    access_list,
                    authorization_list,
                    input,
                },
                authorities,
            ))
        }
        wire::TxType::L1Message => DogeOSEnvelope::L1Message(L1Message {
            to,
            gas_limit,
            value,
            input,
            chain_id: tx.chain_id,
            access_list,
        }),
    };
    let fees = L1FeeInputs {
        rlp_bytes: tx.rlp.as_deref().map(bytes).transpose()?,
        compression_ratio: tx.compression_ratio.as_deref().map(word).transpose()?,
        compressed_size: tx.compressed_size,
    };
    Ok(DogeOSTransaction::from_recovered(
        Recovered::new_unchecked(payload, caller),
        fees,
    ))
}

#[derive(Default)]
struct FirstFrameGas(Option<u64>);

impl Inspector<DogeOSTypes> for FirstFrameGas {
    fn inspector_config(&self) -> InspectorConfig {
        InspectorConfig::without_steps()
    }

    fn call(
        &mut self,
        _: &mut Interpreter<'_, '_, DogeOSTypes>,
        message: &mut Message<DogeOSTypes>,
    ) -> Option<MessageResult<DogeOSTypes>> {
        self.0.get_or_insert(message.gas_limit);
        None
    }

    fn create(
        &mut self,
        _: &mut Interpreter<'_, '_, DogeOSTypes>,
        message: &mut Message<DogeOSTypes>,
    ) -> Option<MessageResult<DogeOSTypes>> {
        self.0.get_or_insert(message.gas_limit);
        None
    }
}

fn tx_result(result: &TxResult<DogeOSTypes>, intrinsic: u64) -> Result<Value> {
    let (status, reason) = if result.is_success() {
        ("success", None)
    } else if result.is_revert() {
        ("revert", None)
    } else {
        ("halt", Some(halt_reason(result.stop)?))
    };
    let logs = result
        .logs
        .iter()
        .map(|log| {
            json!({
                "address": hex::encode_prefixed(log.address),
                "topics": log.data.topics().iter().map(hex::encode_prefixed).collect::<Vec<_>>(),
                "data": hex::encode_prefixed(&log.data.data),
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "status": status, "reason": reason, "error_data": null,
        "gas": {
            "used": result.tx_gas_used(), "spent": result.total_gas_spent,
            "refund": result.final_refunded(), "intrinsic": intrinsic, "floor": result.floor_gas
        },
        "output": (!result.is_halt()).then(|| hex::encode_prefixed(&result.output)),
        "created_address": result.created_address.map(hex::encode_prefixed),
        "logs": logs,
    }))
}

fn halt_reason(stop: InstrStop) -> Result<&'static str> {
    use InstrStop::*;
    Ok(match stop {
        OutOfGas => "out_of_gas",
        MemoryLimitOOG => "memory_limit",
        MemoryOOG => "memory_out_of_gas",
        PrecompileOOG => "precompile_out_of_gas",
        InvalidOperandOOG => "invalid_operand",
        ReentrancySentryOOG => "sstore_sentry",
        OpcodeNotFound => "opcode_not_found",
        InvalidFEOpcode => "invalid_fe_opcode",
        InvalidJump => "invalid_jump",
        NotActivated => "not_activated",
        StackUnderflow => "stack_underflow",
        StackOverflow => "stack_overflow",
        OutOfOffset => "out_of_offset",
        CreateCollision => "create_collision",
        PrecompileError => "precompile_error",
        NonceOverflow => "nonce_overflow",
        CreateContractSizeLimit => "create_code_limit",
        CreateContractStartingWithEF => "create_code_prefix",
        CreateInitCodeSizeLimit => "initcode_limit",
        StateChangeDuringStaticCall => "static_state_change",
        CallNotAllowedInsideStatic => "static_call_with_value",
        OutOfFunds => "out_of_funds",
        CallTooDeep => "call_too_deep",
        _ => return Err(format!("unmapped halt reason: {stop:?}").into()),
    })
}

fn tx_error(error: HandlerError) -> Result<Value> {
    use HandlerError::*;
    let (reason, data) = match error {
        InsufficientFunds { fee, balance } => (
            "insufficient_funds",
            json!({"required": fee.to_string(), "balance": balance.to_string()}),
        ),
        IntrinsicGasTooLow { required, got } => (
            "intrinsic_gas_limit",
            json!({"intrinsic": required, "gas_limit": got}),
        ),
        GasLimitBelowFloor { required, got } => (
            "floor_gas_limit",
            json!({"floor": required, "gas_limit": got}),
        ),
        TxGasLimitGreaterThanCap { gas_limit, cap } => {
            ("tx_gas_cap", json!({"cap": cap, "gas_limit": gas_limit}))
        }
        InvalidNonce { expected, got } if got > expected => {
            ("nonce_too_high", json!({"tx": got, "state": expected}))
        }
        InvalidNonce { expected, got } if got < expected => {
            ("nonce_too_low", json!({"tx": got, "state": expected}))
        }
        PriorityFeeGreaterThanMaxFee => ("priority_fee_over_max", json!({})),
        FeeCapLessThanBaseFee { .. } => ("gas_price_below_base_fee", json!({})),
        GasLimitMoreThanBlock { .. } => ("block_gas_limit", json!({})),
        RejectCallerWithCode => ("caller_has_code", json!({})),
        NonceOverflow => ("nonce_overflow", json!({})),
        CreateInitCodeSizeLimit { .. } => ("initcode_limit", json!({})),
        InvalidChainId { .. } => ("invalid_chain_id", json!({})),
        MissingChainId => ("missing_chain_id", json!({})),
        EmptyAuthorizationList => ("empty_authorizations", json!({})),
        External(_) => match error.external_ref::<DogeOSTxError>() {
            Some(DogeOSTxError::Eip7702NotSupported) => ("set_code_not_supported", json!({})),
            Some(DogeOSTxError::MissingPrevrandao) => ("missing_prevrandao", json!({})),
            Some(DogeOSTxError::MissingRlpBytes) => ("missing_rlp", json!({})),
            Some(DogeOSTxError::OverflowPayment) => ("overflow_payment", json!({})),
            _ => return Err(error.into()),
        },
        _ => return Err(error.into()),
    };
    Ok(json!({
        "status":"error", "reason":reason, "error_data":data, "gas":null,
        "output":null, "created_address":null, "logs":[]
    }))
}
