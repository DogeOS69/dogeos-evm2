//! Recovered transactions and the rollup fee inputs supplied by the block executor.

use alloy_consensus::{
    Transaction, TxEip1559, TxEip2930, TxEip7702, TxEip8141, TxLegacy, transaction::Recovered,
};
use alloy_eips::{eip2718::Typed2718, eip2930::AccessList, eip7702::SignedAuthorization};
use alloy_primitives::{B256, Bytes, TxKind, U256};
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
    /// Raw EIP-7702 authorization entries, including invalid and duplicate entries.
    /// Witness accounting reserves designation bytes for every entry, regardless of refund.
    pub authorization_list_len: usize,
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

impl Typed2718 for L1Message {
    fn ty(&self) -> u8 {
        L1_MESSAGE_TYPE
    }
}

impl Transaction for L1Message {
    fn chain_id(&self) -> Option<u64> {
        self.chain_id
    }

    // L1 messages use the sender's state nonce at execution, with no nonce admission check.
    fn nonce(&self) -> u64 {
        0
    }

    fn gas_limit(&self) -> u64 {
        self.gas_limit
    }

    fn gas_price(&self) -> Option<u128> {
        None
    }

    fn max_fee_per_gas(&self) -> u128 {
        0
    }

    fn max_priority_fee_per_gas(&self) -> Option<u128> {
        None
    }

    fn max_fee_per_blob_gas(&self) -> Option<u128> {
        None
    }

    fn priority_fee_or_price(&self) -> u128 {
        0
    }

    fn effective_gas_price(&self, _base_fee: Option<u64>) -> u128 {
        0
    }

    fn is_dynamic_fee(&self) -> bool {
        false
    }

    fn kind(&self) -> TxKind {
        self.to
    }

    fn is_create(&self) -> bool {
        self.to.is_create()
    }

    fn value(&self) -> U256 {
        self.value
    }

    fn input(&self) -> &Bytes {
        &self.input
    }

    fn access_list(&self) -> Option<&AccessList> {
        Some(&self.access_list)
    }

    fn blob_versioned_hashes(&self) -> Option<&[B256]> {
        None
    }

    fn authorization_list(&self) -> Option<&[SignedAuthorization]> {
        None
    }
}

/// Supported execution payloads. Recovery and envelope decoding belong to the caller.
#[derive(Clone, Debug)]
pub enum DogeOSEnvelope {
    Legacy(TxLegacy),
    Eip2930(TxEip2930),
    Eip1559(TxEip1559),
    Eip7702(LazyTxEip7702),
    Eip8141(TxEip8141),
    L1Message(L1Message),
}

impl DogeOSEnvelope {
    fn transaction(&self) -> &dyn Transaction {
        match self {
            Self::Legacy(tx) => tx,
            Self::Eip2930(tx) => tx,
            Self::Eip1559(tx) => tx,
            Self::Eip7702(tx) => tx,
            Self::Eip8141(tx) => tx,
            Self::L1Message(tx) => tx,
        }
    }
}

impl Typed2718 for DogeOSEnvelope {
    fn ty(&self) -> u8 {
        match self {
            Self::Legacy(_) => 0,
            Self::Eip2930(_) => 1,
            Self::Eip1559(_) => 2,
            Self::Eip7702(_) => 4,
            Self::Eip8141(_) => 6,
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

impl From<TxEip8141> for DogeOSEnvelope {
    fn from(tx: TxEip8141) -> Self {
        Self::Eip8141(tx)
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
    fn transaction(&self) -> &dyn Transaction {
        &self.envelope
    }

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

    /// Changes only the execution gas limit, retaining the original L1 fee inputs.
    pub fn set_gas_limit(&mut self, gas_limit: u64) {
        match &mut self.envelope {
            DogeOSEnvelope::Legacy(tx) => tx.gas_limit = gas_limit,
            DogeOSEnvelope::Eip2930(tx) => tx.gas_limit = gas_limit,
            DogeOSEnvelope::Eip1559(tx) => tx.gas_limit = gas_limit,
            DogeOSEnvelope::Eip7702(tx) => tx.gas_limit = gas_limit,
            DogeOSEnvelope::L1Message(tx) => tx.gas_limit = gas_limit,
            // Frame budgets are individually signed and cannot be replaced by a scalar.
            DogeOSEnvelope::Eip8141(_) => {}
        }
    }

    /// Changes the ordinary transaction nonce. L1 messages have no nonce field and ignore it.
    pub fn set_nonce(&mut self, nonce: u64) {
        match &mut self.envelope {
            DogeOSEnvelope::Legacy(tx) => tx.nonce = nonce,
            DogeOSEnvelope::Eip2930(tx) => tx.nonce = nonce,
            DogeOSEnvelope::Eip1559(tx) => tx.nonce = nonce,
            DogeOSEnvelope::Eip7702(tx) => tx.nonce = nonce,
            DogeOSEnvelope::Eip8141(tx) => tx.nonce = nonce,
            DogeOSEnvelope::L1Message(_) => {}
        }
    }

    /// Changes the execution access list, preserving L1 fee inputs and cached authorities.
    /// Legacy payloads become EIP-2930, following Reth's simulation transaction behavior.
    pub fn set_access_list(&mut self, access_list: AccessList) {
        match &mut self.envelope {
            DogeOSEnvelope::Legacy(tx) => {
                let TxLegacy {
                    chain_id,
                    nonce,
                    gas_price,
                    gas_limit,
                    to,
                    value,
                    input,
                } = core::mem::take(tx);
                self.envelope = DogeOSEnvelope::Eip2930(TxEip2930 {
                    chain_id: chain_id.unwrap_or_default(),
                    nonce,
                    gas_price,
                    gas_limit,
                    to,
                    value,
                    access_list,
                    input,
                });
            }
            DogeOSEnvelope::Eip2930(tx) => tx.access_list = access_list,
            DogeOSEnvelope::Eip1559(tx) => tx.access_list = access_list,
            DogeOSEnvelope::Eip7702(tx) => tx.access_list = access_list,
            DogeOSEnvelope::L1Message(tx) => tx.access_list = access_list,
            DogeOSEnvelope::Eip8141(_) => {}
        }
    }
}

impl Typed2718 for DogeOSTransaction {
    fn ty(&self) -> u8 {
        self.envelope.ty()
    }
}

// Keep both views identical, including fee and authorization semantics of the lazy 7702 payload.
macro_rules! impl_transaction {
    ($ty:ty) => {
        impl Transaction for $ty {
            fn frame_transaction(&self) -> Option<&TxEip8141> {
                self.transaction().frame_transaction()
            }
            fn max_fee_per_gas_u256(&self) -> U256 {
                self.transaction().max_fee_per_gas_u256()
            }
            fn max_priority_fee_per_gas_u256(&self) -> Option<U256> {
                self.transaction().max_priority_fee_per_gas_u256()
            }

            fn chain_id(&self) -> Option<u64> {
                self.transaction().chain_id()
            }
            fn nonce(&self) -> u64 {
                self.transaction().nonce()
            }
            fn gas_limit(&self) -> u64 {
                self.transaction().gas_limit()
            }
            fn gas_price(&self) -> Option<u128> {
                self.transaction().gas_price()
            }
            fn max_fee_per_gas(&self) -> u128 {
                self.transaction().max_fee_per_gas()
            }
            fn max_priority_fee_per_gas(&self) -> Option<u128> {
                self.transaction().max_priority_fee_per_gas()
            }
            fn max_fee_per_blob_gas(&self) -> Option<u128> {
                self.transaction().max_fee_per_blob_gas()
            }
            fn priority_fee_or_price(&self) -> u128 {
                self.transaction().priority_fee_or_price()
            }
            fn effective_gas_price(&self, base_fee: Option<u64>) -> u128 {
                self.transaction().effective_gas_price(base_fee)
            }
            fn is_dynamic_fee(&self) -> bool {
                self.transaction().is_dynamic_fee()
            }
            fn kind(&self) -> TxKind {
                self.transaction().kind()
            }
            fn is_create(&self) -> bool {
                self.transaction().is_create()
            }
            fn value(&self) -> U256 {
                self.transaction().value()
            }
            fn input(&self) -> &Bytes {
                self.transaction().input()
            }
            fn access_list(&self) -> Option<&AccessList> {
                self.transaction().access_list()
            }
            fn blob_versioned_hashes(&self) -> Option<&[B256]> {
                self.transaction().blob_versioned_hashes()
            }
            fn authorization_list(&self) -> Option<&[SignedAuthorization]> {
                self.transaction().authorization_list()
            }
        }
    };
}

impl_transaction!(DogeOSEnvelope);
impl_transaction!(DogeOSTransaction);

#[cfg(feature = "reth")]
impl reth_evm::execute::TransactionEnvMut for DogeOSTransaction {
    fn set_gas_limit(&mut self, gas_limit: u64) {
        DogeOSTransaction::set_gas_limit(self, gas_limit);
    }

    fn set_access_list(&mut self, access_list: AccessList) {
        DogeOSTransaction::set_access_list(self, access_list);
    }
}
