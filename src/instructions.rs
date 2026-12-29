//! DogeOS opcode activation and EIP-2935 history lookups.

use crate::{DogeOSSpecId, DogeOSTypes};
use alloy_primitives::{Address, address, keccak256};
use evm2::{
    EvmConfig, OpcodeConfig,
    interpreter::{Host, InstrStop, Word, instructions as eth, op},
    version::GasId,
};
use evm2_macros::instruction;

pub(crate) const HISTORY_STORAGE_ADDRESS: Address =
    address!("0000F90827F1C53a10cb7A02335B175320002935");
const HISTORY_SERVE_WINDOW: u64 = 8191;

pub(crate) const fn opcode_config<
    C: EvmConfig<DogeOSTypes>,
    const CURIE: bool,
    const GALILEO: bool,
    const KASEI: bool,
>() -> OpcodeConfig<DogeOSTypes> {
    let mut table = OpcodeConfig::base::<C>();
    table.set_instruction::<blockhash>(op::BLOCKHASH, 20);
    table.set_instruction::<zero_difficulty>(op::DIFFICULTY, 2);
    table.set_instruction::<inactive>(op::SELFDESTRUCT, 0);
    if CURIE {
        table.set_instruction::<eth::tload<DogeOSTypes>>(op::TLOAD, 100);
        table.set_instruction::<tstore>(op::TSTORE, 100);
        table.set_instruction::<eth::mcopy<DogeOSTypes>>(op::MCOPY, 3);
    } else {
        table.set_instruction::<inactive>(op::BASEFEE, 2);
        table.set_instruction::<inactive>(op::TLOAD, 100);
        table.set_instruction::<inactive>(op::TSTORE, 100);
        table.set_instruction::<inactive>(op::MCOPY, 3);
    }
    if GALILEO {
        table.set_instruction::<eth::clz<DogeOSTypes>>(op::CLZ, 5);
    } else {
        table.set_instruction::<inactive>(op::CLZ, 5);
    }
    if KASEI {
        table.set_instruction::<eth::vouch<DogeOSTypes>>(op::VOUCH, 100);
        table.set_instruction::<eth::approve<DogeOSTypes>>(op::APPROVE, 0);
        table.set_instruction::<eth::txparam<DogeOSTypes>>(op::TXPARAM, 2);
        table.set_instruction::<eth::framedataload<DogeOSTypes>>(op::FRAMEDATALOAD, 3);
        table.set_instruction::<eth::framedatacopy<DogeOSTypes>>(op::FRAMEDATACOPY, 3);
        table.set_instruction::<eth::frameparam<DogeOSTypes>>(op::FRAMEPARAM, 2);
        table.set_instruction::<eth::hasclaim<DogeOSTypes>>(op::HASCLAIM, 3);
        table.set_instruction::<eth::setselfdelegate<DogeOSTypes>>(op::SETSELFDELEGATE, 0);
    }
    table
}

#[instruction(EvmTypes = DogeOSTypes)]
fn inactive() -> Result {
    Err(InstrStop::NotActivated)?;
}

#[instruction(EvmTypes = DogeOSTypes)]
fn zero_difficulty() -> out {
    *out = Word::ZERO;
}

#[instruction(EvmTypes = DogeOSTypes, no_stack_preamble)]
fn tstore(cx: _) -> Result {
    // The source rejects a static write before inspecting its operands.
    if cx.state.is_static() {
        return Err(InstrStop::StateChangeDuringStaticCall);
    }
    let [key, value] = stack.popn()?;
    let destination = cx.state.message().destination;
    cx.state.host().tstore(&destination, &key, &value);
}

#[instruction(EvmTypes = DogeOSTypes, dynamic_gas)]
fn blockhash(cx: _, [requested]: [Word]) -> Result<out> {
    let current = cx.state.host().block().number;
    if !current
        .checked_sub(*requested)
        .is_some_and(|diff| !diff.is_zero() && diff <= 256)
    {
        *out = Word::ZERO;
        return Ok(());
    }

    let spec = cx.state.host().config_spec_id();
    let number = u64::try_from(*requested).unwrap_or(u64::MAX);
    if !spec.enables(DogeOSSpecId::FEYNMAN) {
        let mut input = [0; 16];
        input[..8].copy_from_slice(&cx.state.host().version().chain_id.to_be_bytes());
        input[8..].copy_from_slice(&number.to_be_bytes());
        *out = Word::from_be_bytes(keccak256(input).0);
        return Ok(());
    }

    let index = Word::from(number % HISTORY_SERVE_WINDOW);
    let metered = spec.enables(DogeOSSpecId::TSUKI_V2);
    let mut cold_cost = 0;
    if metered {
        let params = cx.state.gas_params();
        cx.gas.spend(params.get(GasId::WarmStorageReadCost))?;
        cold_cost = params.get(GasId::ColdStorageAdditionalCost);
    } else {
        // The Shanghai journal did not eagerly load code for this lookup. It followed a
        // designation only when the account already held the code inline or in its cache.
        let delegate = cx
            .state
            .host()
            .state_mut()
            .account(&HISTORY_STORAGE_ADDRESS)
            .map(|mut account| {
                account.warm();
                account
                    .get()
                    .and_then(|info| info.code.as_ref())
                    .and_then(|code| code.eip7702_address())
            })
            .map_err(|error| cx.state.fail(error))?;
        if let Some(delegate) = delegate {
            cx.state
                .host()
                .load_account(&delegate, true, false)
                .map_err(|error| cx.state.fail(error))?;
        }
    }
    // evm2 SLOAD loads account metadata without warming the account. The slot load and its
    // runtime warming are journaled in the active frame and honor the transaction access list.
    let skip_cold = metered && cx.gas.remaining() < cold_cost;
    let loaded = cx
        .state
        .host()
        .sload(&HISTORY_STORAGE_ADDRESS, &index, skip_cold)
        .map_err(|error| cx.state.fail(error))?;
    if metered && loaded.is_cold {
        cx.gas.spend(cold_cost)?;
    }
    *out = loaded.value;
}
