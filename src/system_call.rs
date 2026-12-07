//! Protocol calls that bypass transaction admission and settlement.

use evm2::{
    evm::{ExecutedTx, SystemTx, precompile::PrecompileProvider},
    registry::HandlerResult,
};

use crate::{DogeOSEvm, DogeOSTypes, builder::DogeOSHost, precompile::dogeos_precompiles};

/// Executes a protocol system call. It uses the call gas budget directly and skips transaction
/// validation, nonce changes, the L1 oracle, caller fees, and beneficiary rewards.
///
/// The source journal retains the precompile warm set installed by ordinary transaction
/// preparation, including across transaction finalization. Fresh journals start without that set.
/// System calls can be traced by opting in with [`DogeOSEvm::set_inspect_system_calls`].
pub fn execute_dogeos_system_call<'evm, 'db>(
    evm: &'evm mut DogeOSEvm<'db>,
    tx: SystemTx,
) -> HandlerResult<ExecutedTx<'evm, 'db, DogeOSTypes>> {
    evm.system_call(tx)
}

pub(crate) fn execute<'evm, 'db>(
    evm: &'evm mut DogeOSHost<'db>,
    tx: SystemTx,
) -> HandlerResult<ExecutedTx<'evm, 'db, DogeOSTypes>> {
    if let Some(spec) = evm.ext().prewarmed_spec {
        if spec == evm.config_spec_id() {
            evm.warm_precompiles();
        } else {
            for address in dogeos_precompiles(spec).addresses() {
                evm.state_mut().prewarm(&address);
            }
        }
    }
    evm.system_call(tx)
}
