#![cfg_attr(not(feature = "std"), no_std)]
//! DogeOS execution rules on the evm2 interpreter.
//!
//! Use [DogeOSFactory] to select a fork and attach a database, [DogeOSTransaction] for ordinary
//! transactions, Kasei frames and L1 messages, and [execute_dogeos_system_call] for protocol calls.
//! The returned evm2 transaction handle exposes the result and pending state changes.
//!
//! The integration example is also available in the repository README.
#![doc = "### Example"]
#![doc = "```rust,no_run"]
#![doc = include_str!("../examples/execute.rs")]
#![doc = "```"]

extern crate alloc;

mod builder;
pub mod chain;
mod evm;
pub mod gas;
mod handler;
mod instructions;
pub mod l1block;
pub mod precompile;
mod spec;
mod system_call;
pub mod transaction;
mod value_guard;

pub use alloy_consensus::{
    TxEip1559, TxEip2930, TxEip7702, TxEip8141, TxLegacy, transaction::Recovered,
};
pub use alloy_primitives as primitives;
pub use builder::{
    DogeOSBlockEnv, DogeOSBlockExt, DogeOSConfigSelector, DogeOSFactory, DogeOSMessageExt,
    DogeOSTypes,
};
pub use evm::DogeOSEvm;
pub use evm2;
pub use evm2::evm::{SYSTEM_ADDRESS, SYSTEM_CALL_GAS_LIMIT, SystemTx};
pub use handler::DogeOSTxError;
pub use spec::{DogeOSSpecId, ParseDogeOSSpecIdError};
pub use system_call::execute_dogeos_system_call;
pub use transaction::{
    DogeOSEnvelope, DogeOSTransaction, DogeOSTxEnv, L1_MESSAGE_TYPE, L1FeeInputs, L1Message,
};
