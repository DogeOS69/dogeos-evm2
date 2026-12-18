use alloy_consensus::{TxEip8141, TxLegacy, transaction::Recovered};
use alloy_eips::eip8141::{Frame, FrameLimits, FrameMode, LEANSPHINCS_VERIFIER, TransactionFees};
use alloy_primitives::{Address, B256, Bytes, U256, keccak256};
use dogeos_evm2::l1block::{
    L1_BASE_FEE_SLOT, L1_COMMIT_SCALAR_SLOT, L1_GAS_PRICE_ORACLE_ADDRESS, TX_L1_FEE_PRECISION_U256,
};
use dogeos_evm2::{
    DogeOSBlockEnv, DogeOSFactory, DogeOSSpecId, DogeOSTransaction, L1FeeInputs, gas,
};
use evm2::{
    EvmFeatures,
    bytecode::Bytecode,
    evm::{AccountInfo, InMemoryDB},
    registry::HandlerError,
};

const SENDER: Address = Address::with_last_byte(0xa0);
const PAYER: Address = Address::with_last_byte(0xb0);
const BENEFICIARY: Address = Address::with_last_byte(0xc0);

fn frame(mode: FrameMode, address: Address, flags: u8) -> Frame {
    Frame {
        mode,
        target: address.into(),
        flags,
        limits: FrameLimits {
            execution: 100_000,
            state: 0,
        },
        ..Default::default()
    }
}
fn tx() -> TxEip8141 {
    TxEip8141 {
        chain_id: 20,
        sender: SENDER,
        frames: vec![
            frame(FrameMode::Verify, SENDER, 2),
            frame(FrameMode::Verify, PAYER, 1),
        ],
        fees: TransactionFees {
            max_fee: U256::from(1_000_000),
            max_priority_fee_per_gas: U256::ONE,
        },
        ..Default::default()
    }
}
fn wrap(tx: TxEip8141) -> Recovered<DogeOSTransaction> {
    Recovered::new_unchecked(
        DogeOSTransaction {
            envelope: tx.into(),
            l1_fee: L1FeeInputs {
                rlp_bytes: Some(Bytes::from_static(&[0xc0])),
                compression_ratio: Some(TX_L1_FEE_PRECISION_U256),
                compressed_size: Some(1),
            },
        },
        SENDER,
    )
}
fn database() -> InMemoryDB {
    let mut db = InMemoryDB::default();
    for (address, scope, balance) in [(SENDER, 2, 0), (PAYER, 1, 10_000_000)] {
        db.insert_account_info(
            &address,
            AccountInfo::default()
                .with_balance(U256::from(balance))
                .with_code(Bytecode::new_legacy(Bytes::from(vec![
                    0x60, scope, 0x5f, 0x5f, 0xaa,
                ]))),
        );
    }
    db.insert_account_storage(&L1_GAS_PRICE_ORACLE_ADDRESS, &L1_BASE_FEE_SLOT, &U256::ONE);
    db.insert_account_storage(
        &L1_GAS_PRICE_ORACLE_ADDRESS,
        &L1_COMMIT_SCALAR_SLOT,
        &TX_L1_FEE_PRECISION_U256,
    );
    db
}
fn evm(spec: DogeOSSpecId) -> dogeos_evm2::DogeOSEvm<'static> {
    DogeOSFactory::new(20).create(
        spec,
        DogeOSBlockEnv {
            basefee: U256::ONE,
            beneficiary: BENEFICIARY,
            ..Default::default()
        },
        database(),
    )
}

#[test]
fn minimal_features_and_frame_activation() {
    let before = gas::version(DogeOSSpecId::TSUKI_V2, 20);
    let after = gas::version(DogeOSSpecId::KASEI, 20);
    assert_eq!(
        after.features & !before.features,
        EvmFeatures::EIP8141 | EvmFeatures::EIP7851 | EvmFeatures::EIP8151
    );
    let tx = wrap(tx());
    assert!(matches!(
        evm(DogeOSSpecId::TSUKI_V2).transact(&tx),
        Err(HandlerError::UnsupportedTransactionType(6))
    ));
    let mut evm = evm(DogeOSSpecId::KASEI);
    for address in 10..=17 {
        assert!(!evm.has_precompile(&Address::with_last_byte(address)));
    }
    let result = evm.transact(&tx).unwrap().commit();
    assert!(result.is_success());
    let used = U256::from(result.tx_gas_used());
    assert_eq!(result.frame.unwrap().payer, PAYER);
    assert_eq!(
        evm.state_mut().account(&SENDER).unwrap().balance(),
        U256::ZERO
    );
    assert_eq!(evm.state_mut().account(&SENDER).unwrap().nonce(), 1);
    assert_eq!(
        evm.state_mut().account(&PAYER).unwrap().balance(),
        U256::from(10_000_000) - used * U256::from(2) - U256::from(2)
    );
    assert_eq!(
        evm.state_mut().account(&BENEFICIARY).unwrap().balance(),
        used * U256::from(2) + U256::from(2)
    );
}

#[test]
fn frame_da_fee_is_inside_budget_and_blobs_are_rejected() {
    let mut evm = evm(DogeOSSpecId::KASEI);
    let mut payload = tx();
    let gas = evm2::ethereum::eip8141::FrameGas::calculate(&payload, evm.version()).unwrap();
    payload.fees.max_fee = U256::from(gas.maximum);
    assert!(matches!(
        evm.transact(&wrap(payload.clone())),
        Err(HandlerError::FrameFeeBudgetTooLow { .. })
    ));
    assert_eq!(evm.state_mut().account(&SENDER).unwrap().nonce(), 0);
    payload.fees.max_fee += U256::from(2);
    assert!(
        evm.transact(&wrap(payload.clone()))
            .unwrap()
            .discard()
            .is_success()
    );
    payload.fees.max_fee = U256::from(1_000_000);
    payload.blob_versioned_hashes = vec![B256::repeat_byte(1)];
    assert!(matches!(
        evm.transact(&wrap(payload)),
        Err(HandlerError::TooManyBlobs { max: 0, .. })
    ));
}

#[test]
fn leansphincs_is_verified_directly_and_bad_signatures_are_rejected() {
    let seed = [11; lean_sphincs::SECRET_KEY_LEN];
    let pk = lean_sphincs::key_gen(&seed).to_bytes();
    let message = B256::repeat_byte(3);
    let mut padded = [0; lean_sphincs::MESSAGE_LEN];
    padded[..32].copy_from_slice(message.as_slice());
    let sig = lean_sphincs::sign(&seed, &padded).to_bytes();
    let data: Bytes = [keccak256(pk).as_slice(), message.as_slice(), &pk, &sig]
        .concat()
        .into();
    let mut payload = tx();
    payload.frames.insert(
        0,
        Frame {
            mode: FrameMode::Proof,
            target: LEANSPHINCS_VERIFIER.into(),
            data,
            limits: FrameLimits {
                execution: 22_200,
                state: 0,
            },
            ..Default::default()
        },
    );
    let mut evm = evm(DogeOSSpecId::KASEI);
    assert!(
        evm.transact(&wrap(payload.clone()))
            .unwrap()
            .discard()
            .is_success()
    );
    let mut corrupt = payload.frames[0].data.to_vec();
    *corrupt.last_mut().unwrap() ^= 1;
    payload.frames[0].data = corrupt.into();
    assert!(evm.transact(&wrap(payload)).is_err());
}

#[test]
fn self_delegation_retires_outer_ecdsa_at_kasei() {
    let caller = Address::with_last_byte(0xd0);
    let delegate = Address::with_last_byte(0xe0);
    let mut db = database();
    let code: Bytes = [vec![0x73], delegate.to_vec(), vec![0xa7, 0x00]]
        .concat()
        .into();
    db.insert_account_info(
        &SENDER,
        AccountInfo::default().with_code(Bytecode::new_eip7702(PAYER)),
    );
    db.insert_account_info(
        &PAYER,
        AccountInfo::default().with_code(Bytecode::new_legacy(code)),
    );
    db.insert_account_info(
        &caller,
        AccountInfo::default().with_balance(U256::from(1_000_000)),
    );
    let factory = DogeOSFactory::new(20);
    let mut version = gas::version(DogeOSSpecId::KASEI, 20);
    version.features.remove(EvmFeatures::FEE_CHARGE);
    let mut evm =
        factory.create_with_version(DogeOSSpecId::KASEI, DogeOSBlockEnv::default(), db, version);
    let call = |sender, nonce| {
        Recovered::new_unchecked(
            DogeOSTransaction {
                envelope: TxLegacy {
                    chain_id: Some(20),
                    nonce,
                    to: SENDER.into(),
                    gas_limit: 100_000,
                    ..Default::default()
                }
                .into(),
                l1_fee: L1FeeInputs::default(),
            },
            sender,
        )
    };
    assert!(
        evm.transact(&call(caller, 0))
            .unwrap()
            .commit()
            .is_success()
    );
    let mut account = evm.state_mut().account(&SENDER).unwrap();
    assert!(account.load_code().unwrap().is_ecdsa_disabled());
    drop(account);
    assert!(matches!(
        evm.transact(&call(SENDER, 0)),
        Err(HandlerError::RejectCallerWithCode)
    ));
}
