//! Recovered transactions and the rollup fee inputs supplied by the block executor.

use alloy_consensus::{TxEip1559, TxEip2930, TxEip7702, TxLegacy, transaction::Recovered};
use alloy_eips::{eip2718::Typed2718, eip2930::AccessList};
use alloy_primitives::{Bytes, TxKind, U256};
use evm2::ethereum::LazyTxEip7702;

/// EIP-2718 transaction type of a DogeOS L1 message.
pub const L1_MESSAGE_TYPE: u8 = 0x7e;

/// Inputs to the L1 data fee formula. Compress the signed envelope outside the EVM.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct L1FeeInputs {
    /// Original signed transaction encoding, including its type prefix for a typed transaction.
    pub rlp_bytes: Option<Bytes>,
    /// Original size divided by the compressed size, scaled by 1e9. Used at Feynman.
    pub compression_ratio: Option<U256>,
    /// Compressed size capped at the original size. Used from Galileo.
    pub compressed_size: Option<usize>,
}

/// DogeOS transaction metadata visible to interpreters and inspectors.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DogeOSTxEnv {
    pub l1_fee_inputs: L1FeeInputs,
    /// EIP-7702 refund accrued before the first frame and before the refund cap.
    pub authorization_refund: u64,
}

/// Transaction payload for an L1 message. Supply the authenticated or aliased L1 sender as
/// the recovered signer when constructing the transaction.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct L1Message {
    pub to: TxKind,
    pub gas_limit: u64,
    pub value: U256,
    pub input: Bytes,
    pub chain_id: Option<u64>,
    pub access_list: AccessList,
}

/// Supported execution payloads. Recovery and envelope decoding belong to the caller.
#[derive(Clone, Debug)]
pub enum DogeOSEnvelope {
    Legacy(TxLegacy),
    Eip2930(TxEip2930),
    Eip1559(TxEip1559),
    Eip7702(LazyTxEip7702),
    L1Message(L1Message),
}

impl Typed2718 for DogeOSEnvelope {
    fn ty(&self) -> u8 {
        match self {
            Self::Legacy(_) => 0,
            Self::Eip2930(_) => 1,
            Self::Eip1559(_) => 2,
            Self::Eip7702(_) => 4,
            Self::L1Message(_) => L1_MESSAGE_TYPE,
        }
    }
}

impl From<TxLegacy> for DogeOSEnvelope {
    fn from(tx: TxLegacy) -> Self {
        Self::Legacy(tx)
    }
}

impl From<TxEip2930> for DogeOSEnvelope {
    fn from(tx: TxEip2930) -> Self {
        Self::Eip2930(tx)
    }
}

impl From<TxEip1559> for DogeOSEnvelope {
    fn from(tx: TxEip1559) -> Self {
        Self::Eip1559(tx)
    }
}

impl From<TxEip7702> for DogeOSEnvelope {
    fn from(tx: TxEip7702) -> Self {
        Self::Eip7702(tx.into())
    }
}

impl From<LazyTxEip7702> for DogeOSEnvelope {
    fn from(tx: LazyTxEip7702) -> Self {
        Self::Eip7702(tx)
    }
}

impl From<L1Message> for DogeOSEnvelope {
    fn from(tx: L1Message) -> Self {
        Self::L1Message(tx)
    }
}

/// Envelope and L1 fee inputs dispatched by the DogeOS transaction registry.
#[derive(Clone, Debug)]
pub struct DogeOSTransaction {
    pub envelope: DogeOSEnvelope,
    pub l1_fee: L1FeeInputs,
}

impl DogeOSTransaction {
    /// Attaches fee inputs to a transaction whose sender has already been recovered.
    pub fn from_recovered<T: Into<DogeOSEnvelope>>(
        tx: Recovered<T>,
        l1_fee: L1FeeInputs,
    ) -> Recovered<Self> {
        tx.map(|tx| Self {
            envelope: tx.into(),
            l1_fee,
        })
    }
}

impl Typed2718 for DogeOSTransaction {
    fn ty(&self) -> u8 {
        self.envelope.ty()
    }
}
