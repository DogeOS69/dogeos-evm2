use crate::{
    DogeOSEvm, DogeOSSpecId, DogeOSTransaction, chain::DogeOSChainContext, gas, handler,
    instructions, precompile::dogeos_precompiles, transaction::DogeOSTxEnv,
};
use evm2::{
    Evm, EvmConfig, EvmConfigSelector, EvmFeatures, EvmTypesHost, ExecutionConfig, Inspector,
    OpcodeConfig, SpecId, Version, env::BlockEnv, evm::DynDatabase,
};

/// evm2 type family for DogeOS execution.
#[derive(Clone, Copy, Debug)]
pub struct DogeOSTypes;

impl EvmTypesHost for DogeOSTypes {
    type ConfigSelector = DogeOSConfigSelector;
    type SpecId = DogeOSSpecId;
    type Tx = DogeOSTransaction;
    type EvmExt = DogeOSChainContext;
    type MessageExt = DogeOSMessageExt;
    type MessageResultExt = ();
    type TxEnvExt = DogeOSTxEnv;
    type TxResultExt = ();
    type BlockEnvExt = DogeOSBlockExt;
    type Host<'a> = Evm<'a, Self>;

    fn delegation_resolves_to_empty_code(
        evm: &Evm<'_, Self>,
        target: &alloy_primitives::Address,
    ) -> bool {
        // Use the active DogeOS registry, including the native transfer address.
        // Keep the historical delegation behavior until Kasei activates.
        evm.feature(EvmFeatures::EIP8141) && evm.precompiles().contains(target)
    }
}

/// Represents the presence of the post-Merge header field. evm2 itself stores a concrete value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DogeOSBlockExt {
    pub prevrandao_present: bool,
}

impl Default for DogeOSBlockExt {
    fn default() -> Self {
        Self {
            prevrandao_present: true,
        }
    }
}

pub type DogeOSBlockEnv = BlockEnv<DogeOSTypes>;
pub(crate) type DogeOSHost<'db> = Evm<'db, DogeOSTypes>;

/// DogeOS frame metadata.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DogeOSMessageExt {
    // execute_halted_message reports an already determined result to the inspector.
    pub(crate) pre_halted: bool,
}

/// Fork selection for the evm2 interpreter.
#[derive(Clone, Copy, Debug)]
pub struct DogeOSConfigSelector;

#[doc(hidden)]
pub struct DogeOSConfig<const BASE: u32, const FORK: u32>;

impl<const BASE: u32, const FORK: u32> EvmConfig<DogeOSTypes> for DogeOSConfig<BASE, FORK> {
    const BASE_SPEC_ID: SpecId = SpecId::try_from_u32(BASE).unwrap();
    const OPCODE_CONFIG: &'static OpcodeConfig<DogeOSTypes> = &if FORK >= DogeOSSpecId::KASEI as u32
    {
        instructions::opcode_config::<Self, true, true, true>()
    } else if FORK >= DogeOSSpecId::GALILEO as u32 {
        instructions::opcode_config::<Self, true, true, false>()
    } else if FORK >= DogeOSSpecId::CURIE as u32 {
        instructions::opcode_config::<Self, true, false, false>()
    } else {
        instructions::opcode_config::<Self, false, false, false>()
    };
}

impl EvmConfigSelector<DogeOSTypes> for DogeOSConfigSelector {
    type Config<const BASE: u32, const FORK: u32> = DogeOSConfig<BASE, FORK>;

    fn execution_config(spec: DogeOSSpecId) -> ExecutionConfig<DogeOSTypes> {
        const SHANGHAI: u32 = SpecId::SHANGHAI as u32;
        let config = if spec.enables(DogeOSSpecId::KASEI) {
            ExecutionConfig::for_config::<DogeOSConfig<SHANGHAI, { DogeOSSpecId::KASEI as u32 }>>()
        } else if spec.enables(DogeOSSpecId::GALILEO) {
            ExecutionConfig::for_config::<DogeOSConfig<SHANGHAI, { DogeOSSpecId::GALILEO as u32 }>>(
            )
        } else if spec.enables(DogeOSSpecId::CURIE) {
            ExecutionConfig::for_config::<DogeOSConfig<SHANGHAI, { DogeOSSpecId::CURIE as u32 }>>()
        } else {
            ExecutionConfig::for_config::<DogeOSConfig<SHANGHAI, { DogeOSSpecId::SHANGHAI as u32 }>>(
            )
        };
        config.with_version(gas::version(spec, 1))
    }
}

/// Builds an interpreter for a chain and applies fork transitions between blocks.
#[derive(Clone, Copy, Debug)]
pub struct DogeOSFactory {
    pub chain_id: u64,
}

impl DogeOSFactory {
    pub const fn new(chain_id: u64) -> Self {
        Self { chain_id }
    }

    pub fn execution_config(self, spec: DogeOSSpecId) -> ExecutionConfig<DogeOSTypes> {
        DogeOSConfigSelector::execution_config(spec).with_version(gas::version(spec, self.chain_id))
    }

    pub fn create<'db>(
        self,
        spec: DogeOSSpecId,
        block: DogeOSBlockEnv,
        database: impl DynDatabase + 'db,
    ) -> DogeOSEvm<'db> {
        self.create_with_version(spec, block, database, gas::version(spec, self.chain_id))
    }

    /// Builds a guarded interpreter with runtime overrides from a native Reth environment.
    ///
    /// Start from [`Self::execution_config`] for `spec`, then adjust the runtime version for
    /// simulations. The supplied version's chain ID, gas parameters, limits and RPC control
    /// flags are preserved except that Kasei frame transactions cannot carry blobs.
    /// The fork's opcode table, registry and precompiles always come from
    /// the DogeOS selector; protocol feature bits must still match that fork.
    ///
    /// # Panics
    ///
    /// Panics if protocol features differ from `spec` or the version fails
    /// [`Version::assert_valid`]. Memory limits above `u32::MAX` are clamped by evm2.
    pub fn create_with_version<'db>(
        self,
        spec: DogeOSSpecId,
        block: DogeOSBlockEnv,
        database: impl DynDatabase + 'db,
        mut version: Version,
    ) -> DogeOSEvm<'db> {
        if spec.enables(DogeOSSpecId::KASEI) {
            version.max_blobs_per_tx = 0;
        }
        // These are runtime controls, rather than changes to the inherited protocol rules.
        let rpc_controls = EvmFeatures::TX_CHAIN_ID_CHECK
            | EvmFeatures::NONCE_CHECK
            | EvmFeatures::BALANCE_CHECK
            | EvmFeatures::BALANCE_TOP_UP
            | EvmFeatures::BLOCK_GAS_LIMIT_CHECK
            | EvmFeatures::EIP3607
            | EvmFeatures::PRIORITY_FEE_CHECK
            | EvmFeatures::CODE_SIZE_CHECK
            | EvmFeatures::BASE_FEE_CHECK
            | EvmFeatures::BLOB_BASE_FEE_CHECK
            | EvmFeatures::FEE_CHARGE
            | EvmFeatures::LOG_COLLECTION;
        assert_eq!(
            version.features & !rpc_controls,
            gas::version(spec, version.chain_id).features & !rpc_controls,
            "runtime version must preserve DogeOS fork features"
        );
        DogeOSEvm::new(Evm::new_with_execution_config(
            self.execution_config(spec).with_version(version),
            spec,
            block,
            handler::registry(),
            database,
            dogeos_precompiles(spec),
        ))
    }

    pub fn create_with_inspector<'db>(
        self,
        spec: DogeOSSpecId,
        block: DogeOSBlockEnv,
        database: impl DynDatabase + 'db,
        inspector: impl Inspector<DogeOSTypes> + 'db,
    ) -> DogeOSEvm<'db> {
        let mut evm = self.create(spec, block, database);
        evm.set_inspector(inspector);
        evm
    }

    /// Reconfigures the interpreter while preserving its accepted-state overlay.
    pub fn set_block(self, evm: &mut DogeOSEvm<'_>, spec: DogeOSSpecId, block: DogeOSBlockEnv) {
        if evm.config_spec_id() == spec && evm.version().chain_id == self.chain_id {
            evm.set_block(block);
        } else {
            evm.host.set_block_and_execution_config(
                block,
                self.execution_config(spec),
                spec,
                handler::registry(),
                dogeos_precompiles(spec),
            );
        }
    }
}
