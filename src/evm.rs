//! Guarded execution and downstream integration.

use alloc::{boxed::Box, rc::Rc, vec::Vec};
use core::{
    cell::{Ref, RefCell, RefMut},
    mem::DropGuard,
};

use alloy_consensus::transaction::Recovered;
use alloy_primitives::Address;
use evm2::{
    AccountInfo, EvmFeatures, ExecutedTx, Inspector, SpecId, TxResult, Version,
    env::TxEnv,
    evm::{CacheDB, DbResult, DynDatabase, State, StateChangeSource, SystemTx},
    precompiles::{MovePrecompileError, PrecompileId},
    registry::HandlerResult,
    version::GasParams,
};

use crate::{
    DogeOSBlockEnv, DogeOSSpecId, DogeOSTransaction, DogeOSTypes,
    builder::DogeOSHost,
    chain::DogeOSChainContext,
    system_call,
    value_guard::{GuardedInspector, InspectorState, UserInspector},
};

/// An evm2 interpreter with DogeOS transaction handlers and mandatory frame checks.
///
/// Build it with [`DogeOSFactory`](crate::DogeOSFactory). A user inspector can observe or override
/// execution through evm2's normal hooks. Those hooks are trusted instrumentation with access to
/// the raw host. The ordinary facade methods keep the transfer guard active independently of
/// whether a user inspector is installed. Execution started from a user callback skips callbacks
/// to that same inspector until the original callback returns.
pub struct DogeOSEvm<'db> {
    pub(crate) host: DogeOSHost<'db>,
    inspector: Rc<InspectorState<'db>>,
    inspect_system_calls: bool,
}

impl<'db> DogeOSEvm<'db> {
    pub(crate) fn new(mut host: DogeOSHost<'db>) -> Self {
        let inspector = Rc::new(InspectorState::default());
        host.set_inspector(GuardedInspector::Owned(Rc::clone(&inspector)));
        host.set_inspect_system_calls(true);
        Self {
            host,
            inspector,
            inspect_system_calls: false,
        }
    }

    /// Executes a transaction and returns its result and pending state changes.
    pub fn transact(
        &mut self,
        tx: &Recovered<DogeOSTransaction>,
    ) -> HandlerResult<ExecutedTx<'_, 'db, DogeOSTypes>> {
        self.host.transact(tx)
    }

    /// Executes a transaction using a borrowed user inspector in place of the installed one.
    pub fn transact_with_inspector(
        &mut self,
        tx: &Recovered<DogeOSTransaction>,
        inspector: &mut UserInspector<'_>,
    ) -> HandlerResult<ExecutedTx<'_, 'db, DogeOSTypes>> {
        self.host
            .transact_with_inspector(tx, &mut GuardedInspector::Borrowed(RefCell::new(inspector)))
    }

    /// Executes a transaction and discards its pending state changes.
    pub fn call_tx(
        &mut self,
        tx: &Recovered<DogeOSTransaction>,
    ) -> HandlerResult<TxResult<DogeOSTypes>> {
        self.host.call_tx(tx)
    }

    /// Runs transaction admission without executing a frame or accepting changes.
    pub fn validate_tx(&mut self, tx: &Recovered<DogeOSTransaction>) -> HandlerResult<()> {
        self.host.validate_tx(tx)
    }

    /// Executes the public-pool authorization prefix, discarding its effects.
    pub fn validate_frame_prefix_with_inspector(
        &mut self,
        tx: &Recovered<DogeOSTransaction>,
        prefix_end: usize,
        inspector: &mut UserInspector<'_>,
    ) -> HandlerResult<evm2::ethereum::eip8141::FrameValidationResult> {
        self.host.validate_frame_prefix_with_inspector(
            tx,
            prefix_end,
            &mut GuardedInspector::Borrowed(RefCell::new(inspector)),
        )
    }

    /// Executes a protocol call with no transaction fees or nonce update.
    pub fn system_call(&mut self, tx: SystemTx) -> HandlerResult<ExecutedTx<'_, 'db, DogeOSTypes>> {
        // evm2 normally removes its inspector on this path. Leave the guard installed and
        // control user-hook visibility separately. Reset it even if a user hook unwinds.
        self.host.set_inspect_system_calls(true);
        let muted = &self.inspector.mute_user;
        let previous = muted.replace(!self.inspect_system_calls);
        let _restore = DropGuard::new(muted, |muted| muted.set(previous));
        system_call::execute(&mut self.host, tx)
    }

    /// Sets whether the installed user inspector observes protocol calls. Defaults to false.
    pub fn set_inspect_system_calls(&mut self, inspect: bool) {
        self.inspect_system_calls = inspect;
    }

    /// Returns whether the installed user inspector observes protocol calls.
    pub const fn inspects_system_calls(&self) -> bool {
        self.inspect_system_calls
    }

    /// Installs an owned user inspector.
    pub fn set_inspector(&mut self, inspector: impl Inspector<DogeOSTypes> + 'db) {
        self.set_boxed_inspector(Box::new(inspector));
    }

    /// Installs an already boxed user inspector.
    pub fn set_boxed_inspector(&mut self, inspector: Box<UserInspector<'db>>) {
        self.inspector.user.replace(Some(inspector));
    }

    /// Borrows the installed user inspector.
    pub fn inspector(&self) -> Option<Ref<'_, UserInspector<'db>>> {
        Ref::filter_map(self.inspector.user.borrow(), Option::as_deref).ok()
    }

    /// Mutably borrows the installed user inspector.
    pub fn inspector_mut(&mut self) -> Option<RefMut<'_, UserInspector<'db>>> {
        RefMut::filter_map(self.inspector.user.borrow_mut(), Option::as_deref_mut).ok()
    }

    /// Removes the installed user inspector.
    pub fn clear_inspector(&mut self) -> Option<Box<UserInspector<'db>>> {
        self.inspector.user.borrow_mut().take()
    }

    /// Returns the active precompile addresses and identifiers for downstream tracing.
    pub fn precompile_ids(&self) -> Vec<(Address, PrecompileId)> {
        self.host.precompiles().precompile_ids()
    }

    /// Returns whether an address belongs to the active precompile provider.
    pub fn has_precompile(&self, address: &Address) -> bool {
        self.host.precompiles().contains(address)
    }

    /// Moves precompiles for an RPC simulation while keeping the frame guard installed.
    pub fn move_precompiles(
        &mut self,
        moves: impl IntoIterator<Item = (Address, Address)>,
    ) -> Result<(), MovePrecompileError> {
        self.host
            .precompiles_mut()
            .move_precompiles(&moves.into_iter().collect::<Vec<_>>())
    }

    /// Returns the active block environment.
    pub const fn block(&self) -> &DogeOSBlockEnv {
        self.host.block()
    }

    /// Replaces the block environment on the same fork. Use the factory for fork transitions.
    pub const fn set_block(&mut self, block: DogeOSBlockEnv) {
        self.host.set_block(block);
    }

    /// Returns the DogeOS fork.
    pub const fn config_spec_id(&self) -> DogeOSSpecId {
        self.host.config_spec_id()
    }

    /// Returns the upstream interpreter fork on which the DogeOS rules are based.
    pub fn spec_id(&self) -> SpecId {
        self.host.spec_id()
    }

    /// Returns the interpreter feature and gas configuration.
    pub const fn version(&self) -> &Version {
        self.host.version()
    }

    /// Returns whether an interpreter feature is active.
    pub const fn feature(&self, feature: EvmFeatures) -> bool {
        self.host.feature(feature)
    }

    /// Replaces gas parameters between transactions, preserving the fork, guards and state.
    ///
    /// The Reth v2.11.0 interpreter exposes configuration replacement instead of mutable gas
    /// parameters. Start with `self.version().gas_params`, change it, then install it here.
    pub fn set_gas_params(&mut self, gas_params: GasParams) {
        use evm2::interpreter::Host;

        let mut version = *self.host.version();
        version.gas_params = gas_params;
        let config = self.host.execution_config().clone().with_version(version);
        self.host
            .set_block_and_execution_config_within_spec(*self.host.block(), config);
    }

    /// Returns the chain context, including the most recent fee-oracle snapshot.
    pub const fn ext(&self) -> &DogeOSChainContext {
        self.host.ext()
    }

    /// Returns the current transaction environment.
    pub const fn tx_env(&self) -> &TxEnv<DogeOSTypes> {
        self.host.tx_env()
    }

    /// Returns the state overlay.
    pub const fn state(&self) -> &State<'db> {
        self.host.state()
    }

    /// Provides journaled state access and configuration.
    pub const fn state_mut(&mut self) -> &mut State<'db> {
        self.host.state_mut()
    }

    /// Reads the current account information without loading it into the transaction journal.
    pub fn read_account_info(&mut self, address: &Address) -> DbResult<Option<AccountInfo>> {
        self.host.read_account_info(address)
    }

    /// Accepts writes provided by a downstream state change source.
    pub fn commit_source(&mut self, source: &impl StateChangeSource) {
        self.host.commit_source(source);
    }

    /// Returns the database overlay that holds accepted writes and cached reads.
    pub fn overlay_db(&self) -> &CacheDB<Box<dyn DynDatabase + 'db>> {
        self.host.overlay_db()
    }

    /// Provides mutable access to the database overlay.
    pub fn overlay_db_mut(&mut self) -> &mut CacheDB<Box<dyn DynDatabase + 'db>> {
        self.host.overlay_db_mut()
    }

    /// Returns the backing database.
    pub fn database(&self) -> &(dyn DynDatabase + 'db) {
        self.host.database()
    }

    /// Provides mutable access to the backing database.
    pub fn database_mut(&mut self) -> &mut (dyn DynDatabase + 'db) {
        self.host.database_mut()
    }

    /// Replaces the backing database and drops accepted and cached state.
    pub fn set_database(&mut self, database: impl DynDatabase + 'db) {
        self.host.set_database(database);
    }

    /// Returns the backing database without accepting pending or overlay writes into it.
    pub fn into_db(self) -> Box<dyn DynDatabase + 'db> {
        self.host.into_db()
    }
}
