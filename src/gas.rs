//! DogeOS gas and feature overlays on Ethereum Shanghai.

use crate::DogeOSSpecId;
use evm2::{EvmFeatures, SpecId, Version, version::GasId};

/// EIP-7825 transaction gas cap, active for ordinary transactions from Tsuki.
pub const TSUKI_TX_GAS_LIMIT_CAP: u64 = 1 << 24;

/// Selects the DogeOS runtime parameters for a fork and chain ID.
pub const fn version(spec: DogeOSSpecId, chain_id: u64) -> Version {
    let mut version = Version::new(SpecId::SHANGHAI);
    version.chain_id = chain_id;
    // The source imposes no additional limit at the default feature set. evm2 uses u32 ranges.
    version.memory_limit = u32::MAX as u64;

    // The source recognizes stored designations when calling accounts and checking senders
    // even though the Shanghai journal baseline predates authorization transactions.
    version.features.insert(EvmFeatures::EIP7702);
    if matches!(
        spec,
        DogeOSSpecId::GALILEO | DogeOSSpecId::TSUKI | DogeOSSpecId::TSUKI_V2
    ) {
        version.features.insert(EvmFeatures::CHECK_CREATE_ENDOWMENT);
    }
    if spec.enables(DogeOSSpecId::EUCLID) {
        version
            .gas_params
            .set(GasId::TxEip7702PerEmptyAccountCost, 25_000);
        version.gas_params.set(GasId::TxEip7702AuthRefund, 12_500);
    }
    if spec.enables(DogeOSSpecId::FEYNMAN) {
        version.features.insert(EvmFeatures::EIP7623);
        version.gas_params.set(GasId::TxFloorCostPerToken, 10);
        version.gas_params.set(GasId::TxFloorCostBase, 21_000);
        version.gas_params.set(GasId::TxFloorZeroByteMultiplier, 1);
    }
    if spec.enables(DogeOSSpecId::TSUKI) {
        version.tx_gas_limit_cap = TSUKI_TX_GAS_LIMIT_CAP;
    }
    if spec.enables(DogeOSSpecId::KASEI) {
        version.features.insert(EvmFeatures::EIP8141);
        version.features.insert(EvmFeatures::EIP7851);
        version.features.insert(EvmFeatures::EIP8151);
        version.gas_params.set(GasId::SetSelfDelegate, 9_500);
        // Frame envelopes may carry blob hashes upstream; DogeOS never accepts them.
        version.max_blobs_per_tx = 0;
    }
    version
}
