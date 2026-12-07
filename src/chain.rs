//! DogeOS state used across the transaction handler phases.

use crate::{DogeOSSpecId, l1block::L1BlockInfo};

/// Chain extension of the evm2 host. Fee-charged transactions refresh the oracle snapshot.
#[derive(Clone, Debug, Default)]
pub struct DogeOSChainContext {
    pub(crate) l1_block_info: L1BlockInfo,
    pub(crate) prewarmed_spec: Option<DogeOSSpecId>,
}

impl DogeOSChainContext {
    /// Most recently loaded L1 oracle values.
    pub const fn l1_block_info(&self) -> &L1BlockInfo {
        &self.l1_block_info
    }
}
