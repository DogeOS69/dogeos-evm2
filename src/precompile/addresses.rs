//! DogeOS precompile addresses.

use alloy_primitives::{Address, address};

pub const ECRECOVER: Address = Address::with_last_byte(1);
pub const SHA256: Address = Address::with_last_byte(2);
pub const RIPEMD160: Address = Address::with_last_byte(3);
pub const IDENTITY: Address = Address::with_last_byte(4);
pub const MODEXP: Address = Address::with_last_byte(5);
pub const BN254_ADD: Address = Address::with_last_byte(6);
pub const BN254_MUL: Address = Address::with_last_byte(7);
pub const BN254_PAIRING: Address = Address::with_last_byte(8);
pub const BLAKE2F: Address = Address::with_last_byte(9);
pub const P256VERIFY: Address = address!("0000000000000000000000000000000000000100");
/// Address hardcoded by the deployed native DOGE contract.
pub const TRANSFER: Address = Address::with_last_byte(0xfd);
