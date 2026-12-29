use alloy_consensus::{TxEip8141, TxLegacy, transaction::Recovered};
use alloy_eips::eip8141::{Frame, FrameLimits, FrameMode, LEANSPHINCS_VERIFIER, TransactionFees};
use alloy_primitives::{Address, B256, Bytes, U256};
use dogeos_evm2::l1block::{
    L1_BASE_FEE_SLOT, L1_COMMIT_SCALAR_SLOT, L1_GAS_PRICE_ORACLE_ADDRESS, TX_L1_FEE_PRECISION_U256,
};
use dogeos_evm2::{
    DogeOSBlockEnv, DogeOSFactory, DogeOSSpecId, DogeOSTransaction, L1FeeInputs, gas,
};
use evm2::{
    EvmFeatures, NoopInspector,
    bytecode::Bytecode,
    evm::{AccountInfo, InMemoryDB},
    registry::{FrameTransactionError, HandlerError},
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
        after.features,
        before.features | EvmFeatures::EIP8141 | EvmFeatures::EIP7851 | EvmFeatures::EIP8151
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
    let prefix = evm
        .validate_frame_prefix_with_inspector(&tx, 2, &mut NoopInspector::default())
        .unwrap();
    assert_eq!(prefix.payer, PAYER);
    assert_eq!(
        evm.state_mut().account(&PAYER).unwrap().balance(),
        U256::from(10_000_000)
    );
    assert_eq!(evm.state_mut().account(&SENDER).unwrap().nonce(), 0);
    let result = evm.transact(&tx).unwrap().commit();
    assert!(result.is_success());
    let used = U256::from(result.tx_gas_used());
    let frame = result.frame.unwrap();
    assert_eq!(frame.payer, PAYER);
    assert_eq!(frame.precharge, prefix.max_cost);
    assert_eq!(frame.gas_price, U256::from(2));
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
    payload.fees.max_fee = U256::from(gas.maximum + 1);
    assert!(matches!(
        evm.transact(&wrap(payload.clone())),
        Err(HandlerError::FrameFeeBudgetTooLow { .. })
    ));
    assert_eq!(evm.state_mut().account(&SENDER).unwrap().nonce(), 0);
    payload.fees.max_fee += U256::ONE;
    assert!(
        evm.transact(&wrap(payload.clone()))
            .unwrap()
            .discard()
            .is_success()
    );
    payload.fees.max_fee = U256::from(1_000_000);
    payload.blob_versioned_hashes = vec![B256::repeat_byte(1)];
    let blob_tx = wrap(payload);
    assert!(matches!(
        evm.transact(&blob_tx),
        Err(HandlerError::TooManyBlobs { max: 0, .. })
    ));
    // Native RPC overrides cannot opt into Ethereum blob support.
    let mut version = *evm.version();
    version.max_blobs_per_tx = 1;
    let mut rpc = DogeOSFactory::new(20).create_with_version(
        DogeOSSpecId::KASEI,
        DogeOSBlockEnv::default(),
        database(),
        version,
    );
    assert!(matches!(
        rpc.validate_tx(&blob_tx),
        Err(HandlerError::TooManyBlobs { max: 0, .. })
    ));
}

#[test]
fn simulation_cannot_credit_more_than_an_underfunded_payer_paid() {
    let mut version = gas::version(DogeOSSpecId::KASEI, 20);
    version
        .features
        .remove(EvmFeatures::BALANCE_CHECK | EvmFeatures::BALANCE_TOP_UP);
    let mut evm = DogeOSFactory::new(20).create_with_version(
        DogeOSSpecId::KASEI,
        DogeOSBlockEnv {
            basefee: U256::ONE,
            beneficiary: BENEFICIARY,
            ..Default::default()
        },
        database(),
        version,
    );
    // Only one unit is available toward a two-unit DA fee.
    evm.state_mut()
        .account(&PAYER)
        .unwrap()
        .set_balance(U256::ONE);
    let result = evm.transact(&wrap(tx())).unwrap().commit();
    assert_eq!(result.frame.unwrap().precharge, U256::ONE);
    assert_eq!(
        evm.state_mut().account(&PAYER).unwrap().balance(),
        U256::ZERO
    );
    assert_eq!(
        evm.state_mut().account(&BENEFICIARY).unwrap().balance(),
        U256::ONE
    );
}

#[test]
fn leansphincs_is_verified_directly_and_bad_signatures_are_rejected() {
    let seed = [11; lean_sphincs::SECRET_KEY_LEN];
    let pk = lean_sphincs::key_gen(&seed).to_bytes();
    // The two length bytes and the raw key precede a zero message sentinel.
    // The signed payload commits to the full witness length.
    let mut data = [&[40, 40][..], &pk, &[0; 40]].concat();
    let witness_start = data.len();
    data.resize(witness_start + lean_sphincs::SIG_SIZE, 0);
    let mut payload = tx();
    payload.frames[0].data = Bytes::copy_from_slice(&data[..witness_start]);
    payload.frames.insert(
        0,
        Frame {
            mode: FrameMode::Proof,
            target: LEANSPHINCS_VERIFIER.into(),
            data: data.clone().into(),
            limits: FrameLimits {
                // 23,500 for native verification plus 100 for frame entry.
                execution: 23_600,
                state: 0,
            },
            ..Default::default()
        },
    );
    let sig = lean_sphincs::sign(&seed, &payload.signing_hash_40());
    data[witness_start..].copy_from_slice(&sig.to_bytes());
    payload.frames[0].data = data.into();
    let mut evm = evm(DogeOSSpecId::KASEI);
    // Copy the 82-byte claim from VERIFY calldata. Double HASCLAIM's boolean
    // to approve execution (scope 2) only when this transaction proves the key.
    let verify = [
        &[0x60, 82, 0x5f, 0x5f, 0x37, 0x60, 82, 0x5f, 0x73][..],
        LEANSPHINCS_VERIFIER.as_slice(),
        &[0xb4, 0x80, 0x01, 0x5f, 0x5f, 0xaa],
    ]
    .concat();
    evm.state_mut()
        .account(&SENDER)
        .unwrap()
        .set_code_slow(Bytecode::new_legacy(verify.into()));
    let tx = wrap(payload.clone());
    evm.validate_frame_prefix_with_inspector(&tx, 3, &mut NoopInspector::default())
        .unwrap();
    let result = evm.transact(&tx).unwrap().discard();
    assert!(result.is_success());
    assert_eq!(result.frame.unwrap().receipts[0].gas_used.execution, 23_600);

    let mut repriced = payload.clone();
    repriced.fees.max_fee += U256::ONE;
    let mut corrupt = payload.frames[0].data.to_vec();
    *corrupt.last_mut().unwrap() ^= 1;
    payload.frames[0].data = corrupt.into();
    for invalid in [repriced, payload] {
        let tx = wrap(invalid);
        let expected =
            HandlerError::InvalidFrameTransaction(FrameTransactionError::ProofFrameFailed);
        assert_eq!(
            evm.validate_frame_prefix_with_inspector(&tx, 3, &mut NoopInspector::default())
                .unwrap_err(),
            expected
        );
        assert_eq!(evm.transact(&tx).unwrap_err(), expected);
    }
}

#[test]
fn vouch_activates_at_kasei_and_costs_one_warm_read() {
    let caller = Address::with_last_byte(0xd0);
    let tx = Recovered::new_unchecked(
        DogeOSTransaction {
            envelope: TxLegacy {
                chain_id: Some(20),
                to: SENDER.into(),
                gas_limit: 50_000,
                ..Default::default()
            }
            .into(),
            l1_fee: L1FeeInputs::default(),
        },
        caller,
    );
    // PUSH1 1, PUSH0, VOUCH, STOP
    let code = Bytecode::new_legacy(Bytes::from_static(&[0x60, 1, 0x5f, 0xa5, 0]));
    for spec in [DogeOSSpecId::TSUKI_V2, DogeOSSpecId::KASEI] {
        let mut db = database();
        db.insert_account_info(&SENDER, AccountInfo::default().with_code(code.clone()));
        let mut version = gas::version(spec, 20);
        version.features.remove(EvmFeatures::FEE_CHARGE);
        let mut evm = DogeOSFactory::new(20).create_with_version(
            spec,
            DogeOSBlockEnv::default(),
            db,
            version,
        );
        let result = evm.call_tx(&tx).unwrap();
        if spec == DogeOSSpecId::KASEI {
            assert!(result.is_success());
            assert_eq!(result.tx_gas_used(), 21_105);
        } else {
            assert_eq!(result.stop, evm2::interpreter::InstrStop::NotActivated);
        }
    }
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
    let result = evm.transact(&call(caller, 0)).unwrap().commit();
    assert!(result.is_success());
    // Intrinsic, PUSH20, warm read and the 9,000-gas delegation write.
    assert_eq!(result.tx_gas_used(), 30_103);
    let mut account = evm.state_mut().account(&SENDER).unwrap();
    assert!(account.load_code().unwrap().is_ecdsa_disabled());
    drop(account);
    assert!(matches!(
        evm.transact(&call(SENDER, 0)),
        Err(HandlerError::RejectCallerWithCode)
    ));
}

#[test]
fn frame_delegation_skips_stored_code_only_at_precompiles() {
    use alloy_eips::eip8141::FrameStatus;
    let wallet = Address::with_last_byte(0x90);
    // The DogeOS transfer precompile and an ordinary account both have INVALID
    // as stored code. A delegated precompile executes neither the handler nor
    // the stored code, while an ordinary delegation must execute the latter.
    for (target, expected) in [
        (Address::with_last_byte(0xfd), FrameStatus::Success),
        (Address::with_last_byte(0xfe), FrameStatus::Failure),
    ] {
        let mut evm = evm(DogeOSSpecId::KASEI);
        evm.state_mut()
            .account(&wallet)
            .unwrap()
            .set_code_slow(Bytecode::new_eip7702(target));
        evm.state_mut()
            .account(&target)
            .unwrap()
            .set_code_slow(Bytecode::new_legacy(Bytes::from_static(&[0xfe])));
        let mut payload = tx();
        payload.frames.push(frame(FrameMode::Sender, wallet, 0));
        let result = evm.transact(&wrap(payload)).unwrap().discard();
        assert_eq!(
            result.frame.unwrap().receipts[2].status,
            expected,
            "{target}"
        );
    }
}

#[test]
fn frame_fee_caps_apply_before_payer_settlement() {
    let mut evm = evm(DogeOSSpecId::KASEI);
    for priority in [false, true] {
        let mut payload = tx();
        let field = if priority {
            &mut payload.fees.max_priority_fee_per_gas
        } else {
            &mut payload.fees.max_fee
        };
        *field = U256::from(u128::MAX) + U256::ONE;
        let tx = wrap(payload);
        let expected = HandlerError::InvalidFrameTransaction(FrameTransactionError::FeeOverflow);
        assert_eq!(
            evm.validate_frame_prefix_with_inspector(&tx, 2, &mut NoopInspector::default())
                .unwrap_err(),
            expected
        );
        assert_eq!(evm.transact(&tx).unwrap_err(), expected);
    }
}
