//! Stateful native DOGE transfer precompile.

use alloy_primitives::{Address, Bytes, U256, address};
use evm2::{
    PrecompileError,
    interpreter::GasTracker,
    precompiles::{PrecompileId, PrecompileResult},
};

use super::{Message, PrecompileOutput, halt};
use crate::builder::DogeOSHost;

pub const NATIVE_DOGE_TOKEN_ADDRESS: Address = address!("530000000000000000000000000000000000d09e");
pub const GAS_COST: u64 = 9_000;
pub const ID: PrecompileId = PrecompileId::custom("TRANSFER");

pub(super) fn run(
    evm: &mut DogeOSHost<'_>,
    message: &Message,
    gas: &mut GasTracker,
) -> PrecompileResult {
    if message.is_static() {
        return halt("transfer precompile cannot be called in a static context");
    }
    if !message.is_direct_call() {
        return halt(
            "transfer precompile must be called directly, not via delegatecall or callcode",
        );
    }
    if message.caller != NATIVE_DOGE_TOKEN_ADDRESS {
        return halt("transfer precompile can only be called by the allowed caller");
    }

    gas.spend(GAS_COST)?;
    let input = evm.message_input(message);
    if input.len() != 96 {
        return halt("transfer precompile expects exactly 96 bytes of calldata");
    }
    let from = Address::from_slice(&input[12..32]);
    let to = Address::from_slice(&input[44..64]);
    let value = U256::from_be_slice(&input[64..96]);

    let state = evm.state_mut();
    if from != to && state.account(&to)?.balance().checked_add(value).is_none() {
        return Err(PrecompileError::Revert(Bytes::new()));
    }
    // These are journaled runtime warmings. A transfer revert or any enclosing frame revert
    // rolls them back along with the balance changes.
    let mut sender = state.account(&from)?;
    sender.warm();
    let enough = sender.balance() >= value;
    drop(sender);
    state.account(&to)?.warm();
    // Self-transfers check funds without touching the account. A zero transfer to a
    // different address touches only the receiver, as in the source journal.
    if !enough || (from != to && !state.transfer(&from, &to, &value)?) {
        return Err(PrecompileError::Revert(Bytes::new()));
    }
    Ok(PrecompileOutput::default())
}
