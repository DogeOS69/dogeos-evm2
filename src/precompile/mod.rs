//! Historical precompile table and DogeOS-specific input rules.

use alloc::borrow::Cow;
use alloy_primitives::U256;
use evm2::{
    Precompiles, SpecId,
    evm::precompile::PrecompileOutput,
    interpreter::GasTracker,
    precompiles::{Precompile, PrecompileHalt, PrecompileId, PrecompileResult, modexp, secp256r1},
};

use crate::{DogeOSSpecId, DogeOSTypes, builder::DogeOSHost};

pub mod addresses;
pub mod transfer;

type Message = evm2::interpreter::Message<DogeOSTypes>;

/// Builds the precompile provider for a DogeOS fork. An address that is registered but historically
/// disabled still participates in prewarming and fails with a precompile halt when called.
pub fn dogeos_precompiles(spec: DogeOSSpecId) -> Precompiles<DogeOSTypes> {
    let mut table = Precompiles::base(SpecId::SHANGHAI);
    let map = table.as_map_mut();
    if !spec.enables(DogeOSSpecId::BERNOULLI) {
        map.insert(Precompile::new(
            addresses::SHA256,
            PrecompileId::Sha256,
            disabled,
        ));
    }
    map.insert(Precompile::new(
        addresses::BLAKE2F,
        PrecompileId::Blake2F,
        disabled,
    ));
    map.insert(Precompile::new(
        addresses::RIPEMD160,
        PrecompileId::Ripemd160,
        if spec.enables(DogeOSSpecId::TSUKI) {
            ripemd160
        } else {
            disabled
        },
    ));
    if !spec.enables(DogeOSSpecId::FEYNMAN) {
        map.insert(Precompile::new(
            addresses::BN254_PAIRING,
            PrecompileId::Bn254Pairing,
            pairing,
        ));
    }
    map.insert(Precompile::new(
        addresses::MODEXP,
        PrecompileId::ModExp,
        if spec.enables(DogeOSSpecId::GALILEO) {
            modexp_osaka
        } else {
            modexp_limited
        },
    ));
    if spec.enables(DogeOSSpecId::EUCLID) {
        map.insert(Precompile::new(
            addresses::P256VERIFY,
            PrecompileId::P256Verify,
            if spec.enables(DogeOSSpecId::GALILEO) {
                p256_osaka
            } else {
                p256
            },
        ));
    }
    if spec.enables(DogeOSSpecId::TSUKI) {
        map.insert(Precompile::new(
            addresses::TRANSFER,
            transfer::ID,
            transfer::run,
        ));
    }
    table
}

fn halt(message: &'static str) -> PrecompileResult {
    Err(PrecompileHalt::Other(Cow::Borrowed(message)).into())
}

fn disabled(_: &mut DogeOSHost<'_>, _: &Message, _: &mut GasTracker) -> PrecompileResult {
    halt("NotImplemented: Precompile not implemented")
}

fn ripemd160(evm: &mut DogeOSHost<'_>, msg: &Message, gas: &mut GasTracker) -> PrecompileResult {
    let input = evm.message_input(msg);
    if input.len() > 32 {
        return halt("Ripemd160InputOverflow: ripemd160 input overflow");
    }
    evm2::precompiles::hash::run_ripemd160(input, gas)
}

fn pairing(evm: &mut DogeOSHost<'_>, msg: &Message, gas: &mut GasTracker) -> PrecompileResult {
    let input = evm.message_input(msg);
    if input.len() > 4 * 192 {
        return halt("BN128PairingInputOverflow: input overflow");
    }
    evm2::precompiles::bn254::pair::run_istanbul(input, gas)
}

fn modexp_limited(
    evm: &mut DogeOSHost<'_>,
    msg: &Message,
    gas: &mut GasTracker,
) -> PrecompileResult {
    let input = evm.message_input(msg);
    for (offset, error) in [
        (0, "ModexpBaseOverflow: modexp base overflow"),
        (32, "ModexpExpOverflow: modexp exp overflow"),
        (64, "ModexpModOverflow: modexp mod overflow"),
    ] {
        if modexp_length(input, offset) > U256::from(32) {
            return halt(error);
        }
    }
    modexp::run_berlin(input, gas)
}

fn modexp_osaka(evm: &mut DogeOSHost<'_>, msg: &Message, gas: &mut GasTracker) -> PrecompileResult {
    let input = evm.message_input(msg);
    // The source checks the Osaka minimum before lengths, then checks lengths before dynamic gas.
    // evm2 normally checks the size cap after charging dynamic gas.
    if gas.remaining() < 500 {
        return Err(PrecompileHalt::OutOfGas.into());
    }
    let limit = U256::from(1024);
    if [0, 32, 64]
        .into_iter()
        .any(|offset| modexp_length(input, offset) > limit)
    {
        return Err(PrecompileHalt::ModexpEip7823LimitSize.into());
    }
    modexp::run_osaka(input, gas)
}

fn modexp_length(input: &[u8], offset: usize) -> U256 {
    let mut length = [0; 32];
    if let Some(rest) = input.get(offset..) {
        let bytes = rest.len().min(32);
        length[..bytes].copy_from_slice(&rest[..bytes]);
    }
    U256::from_be_bytes(length)
}

fn p256(evm: &mut DogeOSHost<'_>, msg: &Message, gas: &mut GasTracker) -> PrecompileResult {
    secp256r1::run(evm.message_input(msg), gas)
}

fn p256_osaka(evm: &mut DogeOSHost<'_>, msg: &Message, gas: &mut GasTracker) -> PrecompileResult {
    secp256r1::run_osaka(evm.message_input(msg), gas)
}
