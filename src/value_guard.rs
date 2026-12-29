//! Preflight checks for value transfers made by the native frame runner.

use alloc::{boxed::Box, rc::Rc};
use core::cell::{Cell, RefCell};

use alloy_primitives::{Address, Log, U256};
use evm2::{
    Inspector, InspectorConfig,
    constants::CALL_DEPTH_LIMIT,
    evm::DbResult,
    interpreter::{
        GasTracker, InstrStop, Interpreter, Message as EvmMessage, MessageKind,
        MessageResult as EvmMessageResult, create_preaccess_failure,
    },
};

use crate::{DogeOSTypes, builder::DogeOSHost};

type Frame<'frame, 'db> = Interpreter<'frame, 'db, DogeOSTypes>;
type Message = EvmMessage<DogeOSTypes>;
type MessageResult = EvmMessageResult<DogeOSTypes>;
pub(crate) type UserInspector<'a> = dyn Inspector<DogeOSTypes> + 'a;

#[derive(Default)]
pub(crate) struct InspectorState<'db> {
    pub(crate) user: RefCell<Option<Box<UserInspector<'db>>>>,
    pub(crate) mute_user: Cell<bool>,
}

pub(crate) enum GuardedInspector<'a, 'db> {
    Owned(Rc<InspectorState<'db>>),
    Borrowed(RefCell<&'a mut UserInspector<'a>>),
}

impl GuardedInspector<'_, '_> {
    fn with_user<R>(&mut self, f: impl FnOnce(&mut UserInspector<'_>) -> R) -> Option<R> {
        // A callback may launch another message through the raw host. The guard still checks it,
        // but the user inspector cannot be mutably borrowed again until its callback returns.
        match &*self {
            Self::Owned(state) if state.mute_user.get() => None,
            Self::Owned(state) => state.user.try_borrow_mut().ok()?.as_deref_mut().map(f),
            Self::Borrowed(user) => Some(f(*user.try_borrow_mut().ok()?)),
        }
    }
}

impl Inspector<DogeOSTypes> for GuardedInspector<'_, '_> {
    fn inspector_config(&self) -> InspectorConfig {
        let config = match self {
            Self::Owned(state) if state.mute_user.get() => None,
            Self::Owned(state) => state
                .user
                .try_borrow()
                .ok()
                .and_then(|user| user.as_deref().map(Inspector::inspector_config)),
            Self::Borrowed(user) => user.try_borrow().ok().map(|user| user.inspector_config()),
        };
        config.unwrap_or_else(InspectorConfig::without_steps)
    }

    fn initialize_interp(&mut self, frame: &mut Frame<'_, '_>) {
        self.with_user(|user| user.initialize_interp(frame));
    }

    fn step(&mut self, frame: &mut Frame<'_, '_>) {
        self.with_user(|user| user.step(frame));
    }

    fn step_end(&mut self, frame: &mut Frame<'_, '_>) {
        self.with_user(|user| user.step_end(frame));
    }

    fn log(&mut self, log: &Log, host: &mut DogeOSHost<'_>) {
        self.with_user(|user| user.log(log, host));
    }

    fn call(&mut self, frame: &mut Frame<'_, '_>, message: &mut Message) -> Option<MessageResult> {
        let pre_halted = message.ext.pre_halted;
        self.with_user(|user| user.call(frame, message))
            .flatten()
            .or_else(|| preflight(frame, message, pre_halted))
    }

    fn call_end(
        &mut self,
        frame: &mut Frame<'_, '_>,
        message: &Message,
        result: &mut MessageResult,
    ) {
        self.with_user(|user| user.call_end(frame, message, result));
    }

    fn create(
        &mut self,
        frame: &mut Frame<'_, '_>,
        message: &mut Message,
    ) -> Option<MessageResult> {
        let pre_halted = message.ext.pre_halted;
        self.with_user(|user| user.create(frame, message))
            .flatten()
            .or_else(|| preflight(frame, message, pre_halted))
    }

    fn create_end(
        &mut self,
        frame: &mut Frame<'_, '_>,
        message: &Message,
        result: &mut MessageResult,
    ) {
        self.with_user(|user| user.create_end(frame, message, result));
    }

    fn ecrecover(&mut self, address: Address, digest: alloy_primitives::B256, permitted: bool) {
        self.with_user(|user| user.ecrecover(address, digest, permitted));
    }

    fn frame_transaction_start(
        &mut self,
        tx: &alloc::sync::Arc<alloy_consensus::TxEip8141>,
        gas: &evm2::ethereum::eip8141::FrameGas,
        host: &mut DogeOSHost<'_>,
    ) {
        self.with_user(|user| user.frame_transaction_start(tx, gas, host));
    }

    fn frame_start(
        &mut self,
        index: usize,
        frame: &alloy_eips::eip8141::Frame,
        host: &mut DogeOSHost<'_>,
    ) {
        self.with_user(|user| user.frame_start(index, frame, host));
    }

    fn frame_end(
        &mut self,
        index: usize,
        receipt: &alloy_eips::eip8141::FrameReceipt,
        output: &alloy_primitives::Bytes,
        stop: InstrStop,
        host: &mut DogeOSHost<'_>,
    ) {
        self.with_user(|user| user.frame_end(index, receipt, output, stop, host));
    }

    fn frame_transaction_end(
        &mut self,
        result: &evm2::TxResult<DogeOSTypes>,
        host: &mut DogeOSHost<'_>,
    ) {
        self.with_user(|user| user.frame_transaction_end(result, host));
    }

    fn selfdestruct(
        &mut self,
        contract: &Address,
        target: &Address,
        value: &U256,
        host: &mut DogeOSHost<'_>,
    ) {
        self.with_user(|user| user.selfdestruct(contract, target, value, host));
    }
}

fn preflight(
    frame: &mut Frame<'_, '_>,
    message: &Message,
    pre_halted: bool,
) -> Option<MessageResult> {
    if pre_halted || message.value.is_zero() || message.caller == message.destination {
        return None;
    }

    // These are the kinds for which evm2 actually transfers value. In opcode-produced messages,
    // CALLCODE always targets the caller and STATICCALL always carries zero value.
    let create = match message.kind {
        MessageKind::Call | MessageKind::CallCode | MessageKind::StaticCall => false,
        MessageKind::Create | MessageKind::Create2 => true,
        _ => return None,
    };
    match check_transfer(frame.host(), message, create) {
        Ok(false) => None,
        Ok(true) => Some(MessageResult {
            // The pinned evm2 has no transfer-overflow stop. This existing exceptional halt
            // consumes the frame's gas without classifying the failure as out of gas.
            stop: InstrStop::InvalidFEOpcode,
            // Inspector results bypass execute_message_impl's gas settlement.
            gas: GasTracker::new_spent_with_reservoir(message.gas_limit, message.reservoir),
            ..MessageResult::default()
        }),
        Err(error) => {
            frame.fail(error);
            None
        }
    }
}

fn check_transfer(host: &mut DogeOSHost<'_>, message: &Message, create: bool) -> DbResult<bool> {
    let initial_depth = host.initial_call_depth();
    if message.depth.saturating_sub(initial_depth) > CALL_DEPTH_LIMIT {
        return Ok(false);
    }

    // The native CREATE checkpoint preserves the nested creator nonce on child failure.
    if create
        && message.depth > initial_depth
        && host.feature(evm2::EvmFeatures::CHECK_CREATE_ENDOWMENT)
    {
        return Ok(false);
    }

    let state = host.state_mut();
    let sender = state.account_info_untracked(&message.caller)?;
    let (balance, nonce) = sender.map_or((U256::ZERO, 0), |info| (info.balance, info.nonce));
    let fails_before_transfer = if create {
        create_preaccess_failure(balance, nonce, message.value, message.depth, initial_depth)
            .is_some()
    } else {
        balance < message.value
    };
    if fails_before_transfer {
        return Ok(false);
    }

    let Some(recipient) = state.account_info_untracked(&message.destination)? else {
        return Ok(false);
    };
    if (create && (recipient.nonce != 0 || !recipient.is_empty_code_hash()))
        || recipient.balance.checked_add(message.value).is_some()
    {
        return Ok(false);
    }

    if create {
        // The native create runner bumps a nested creator and warms the destination before its
        // create checkpoint. Keep those effects, which the parent's checkpoint can still roll
        // back, when intercepting the overflow before either balance is written.
        if message.depth > initial_depth {
            state.account(&message.caller)?.bump_nonce();
        }
        state.account(&message.destination)?.warm();
    }
    Ok(true)
}
