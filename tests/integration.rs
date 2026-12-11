use alloy_consensus::Transaction;
use dogeos_evm2::{
    DogeOSBlockEnv, DogeOSEnvelope, DogeOSFactory, DogeOSSpecId, DogeOSTransaction, DogeOSTypes,
    L1FeeInputs, L1Message, Recovered, TxEip1559, TxEip2930, TxEip7702, TxLegacy,
    evm2::{
        EvmFeatures, Inspector, InspectorConfig,
        bytecode::Bytecode,
        ethereum::{LazyAuthorization, LazyTxEip7702},
        evm::{AccountInfo, InMemoryDB},
        interpreter::{InstrStop, Interpreter, Message, MessageResult},
        version::GasId,
    },
    primitives::{Address, B256, Bytes, U256},
};
use std::{cell::Cell, rc::Rc};

fn transaction(envelope: impl Into<DogeOSEnvelope>) -> DogeOSTransaction {
    DogeOSTransaction {
        envelope: envelope.into(),
        l1_fee: L1FeeInputs {
            rlp_bytes: Some(Bytes::from_static(&[0xc0])),
            compression_ratio: Some(U256::from(1_000_000_000)),
            compressed_size: Some(1),
        },
    }
}

#[test]
fn transaction_views_preserve_all_payload_variants() {
    let variants: Vec<DogeOSEnvelope> = vec![
        TxLegacy {
            nonce: 3,
            gas_limit: 60_000,
            gas_price: 11,
            ..Default::default()
        }
        .into(),
        TxEip2930 {
            nonce: 3,
            gas_limit: 60_000,
            gas_price: 11,
            ..Default::default()
        }
        .into(),
        TxEip1559 {
            nonce: 3,
            gas_limit: 60_000,
            max_fee_per_gas: 11,
            max_priority_fee_per_gas: 2,
            ..Default::default()
        }
        .into(),
        TxEip7702 {
            nonce: 3,
            gas_limit: 60_000,
            max_fee_per_gas: 11,
            max_priority_fee_per_gas: 2,
            ..Default::default()
        }
        .into(),
        L1Message {
            gas_limit: 60_000,
            ..Default::default()
        }
        .into(),
    ];
    for (envelope, ty) in variants.into_iter().zip([0, 1, 2, 4, 0x7e]) {
        use alloy_eips::Typed2718;
        let mut tx = transaction(envelope);
        assert_eq!(tx.ty(), ty);
        assert_eq!(tx.gas_limit(), 60_000);
        let fee_inputs = tx.l1_fee.clone();
        let input = tx.input().clone();
        let destination = tx.kind();
        tx.set_gas_limit(70_000);
        tx.set_nonce(9);
        assert_eq!(tx.gas_limit(), 70_000);
        assert_eq!(tx.nonce(), if ty == 0x7e { 0 } else { 9 });
        assert_eq!(tx.input(), &input);
        assert_eq!(tx.kind(), destination);
        assert_eq!(tx.l1_fee, fee_inputs);
        assert_eq!(tx.blob_versioned_hashes(), None);
        assert_eq!(tx.authorization_list().is_some(), ty == 4);
        if ty == 0x7e {
            assert_eq!(tx.gas_price(), None);
            assert_eq!(tx.max_fee_per_gas(), 0);
            assert_eq!(tx.max_priority_fee_per_gas(), None);
            assert_eq!(tx.priority_fee_or_price(), 0);
            assert_eq!(tx.effective_gas_price(Some(100)), 0);
            assert!(!tx.is_dynamic_fee());
        } else if ty <= 1 {
            assert_eq!(tx.gas_price(), Some(11));
            assert_eq!(tx.effective_gas_price(Some(7)), 11);
        } else {
            assert_eq!(tx.gas_price(), None);
            assert_eq!(tx.effective_gas_price(Some(7)), 9);
            assert_eq!(tx.effective_gas_price(Some(10)), 11);
        }
    }
}

#[test]
fn access_list_mutation_preserves_metadata_and_cached_authorities() {
    use alloy_eips::{
        eip2930::{AccessList, AccessListItem},
        eip7702::{Authorization, SignedAuthorization},
    };
    let authority = Address::repeat_byte(0x77);
    let signed = SignedAuthorization::new_unchecked(
        Authorization {
            chain_id: U256::ZERO,
            address: Address::repeat_byte(0x44),
            nonce: 2,
        },
        0,
        U256::ONE,
        U256::ONE,
    );
    let lazy = LazyTxEip7702::from_cached_recovered_authorizations(
        TxEip7702 {
            authorization_list: vec![signed],
            ..Default::default()
        },
        vec![Some(authority)],
    );
    let mut tx = transaction(lazy);
    let fees = tx.l1_fee.clone();
    let access_list = AccessList(vec![AccessListItem {
        address: authority,
        storage_keys: vec![B256::ZERO],
    }]);
    tx.set_gas_limit(90_000);
    tx.set_nonce(12);
    tx.set_access_list(access_list.clone());
    assert_eq!(tx.access_list(), Some(&access_list));
    assert_eq!(tx.l1_fee, fees);
    let DogeOSEnvelope::Eip7702(lazy) = tx.envelope else {
        panic!("7702 kind changed")
    };
    let auth = lazy.authorizations().next().unwrap();
    assert!(matches!(auth, LazyAuthorization::Recovered { .. }));
    assert_eq!(auth.authority(), Some(authority));

    let mut legacy = transaction(TxLegacy {
        chain_id: Some(20),
        nonce: 4,
        gas_price: 3,
        ..Default::default()
    });
    let fees = legacy.l1_fee.clone();
    legacy.set_access_list(access_list.clone());
    assert!(matches!(legacy.envelope, DogeOSEnvelope::Eip2930(_)));
    assert_eq!(legacy.chain_id(), Some(20));
    assert_eq!(legacy.nonce(), 4);
    assert_eq!(legacy.gas_price(), Some(3));
    assert_eq!(legacy.access_list(), Some(&access_list));
    assert_eq!(legacy.l1_fee, fees);

    let mut l1 = transaction(L1Message::default());
    l1.set_access_list(access_list.clone());
    assert!(matches!(l1.envelope, DogeOSEnvelope::L1Message(_)));
    assert_eq!(l1.access_list(), Some(&access_list));
}

#[derive(Clone, Default)]
struct Trace {
    calls: Rc<Cell<usize>>,
    ends: Rc<Cell<usize>>,
}

impl Inspector<DogeOSTypes> for Trace {
    fn inspector_config(&self) -> InspectorConfig {
        InspectorConfig::without_steps()
    }

    fn call(
        &mut self,
        _: &mut Interpreter<'_, '_, DogeOSTypes>,
        _: &mut Message<DogeOSTypes>,
    ) -> Option<MessageResult<DogeOSTypes>> {
        self.calls.set(self.calls.get() + 1);
        None
    }

    fn call_end(
        &mut self,
        _: &mut Interpreter<'_, '_, DogeOSTypes>,
        _: &Message<DogeOSTypes>,
        result: &mut MessageResult<DogeOSTypes>,
    ) {
        self.ends.set(self.ends.get() + 1);
        assert_eq!(result.stop, InstrStop::InvalidFEOpcode);
    }
}

#[test]
fn gas_configuration_keeps_overlay_fork_precompiles_and_guarded_inspectors() {
    let caller = Address::repeat_byte(0x11);
    let recipient = Address::repeat_byte(0x22);
    let factory = DogeOSFactory::new(20);
    let mut evm = factory.create(
        DogeOSSpecId::TSUKI_V2,
        DogeOSBlockEnv::default(),
        InMemoryDB::default(),
    );
    evm.overlay_db_mut()
        .insert_account_info(&caller, AccountInfo::default().with_balance(U256::from(20)));
    evm.overlay_db_mut()
        .insert_account_info(&recipient, AccountInfo::default().with_balance(U256::MAX));
    let installed = Trace::default();
    evm.set_inspector(installed.clone());
    // Within-fork gas changes must retain a modified provider too.
    evm.move_precompiles([(Address::with_last_byte(1), Address::with_last_byte(0x99))])
        .unwrap();
    let old_precompiles = evm.precompile_ids();
    let mut params = evm.version().gas_params;
    params.set(GasId::TxBaseStipend, 22_000);
    evm.set_gas_params(params);
    assert_eq!(evm.version().gas_params.get(GasId::TxBaseStipend), 22_000);
    assert_eq!(evm.version().chain_id, 20);
    assert_eq!(evm.config_spec_id(), DogeOSSpecId::TSUKI_V2);
    assert_eq!(evm.precompile_ids(), old_precompiles);
    assert!(evm.inspector().is_some());
    let tx = Recovered::new_unchecked(
        transaction(L1Message {
            to: recipient.into(),
            value: U256::ONE,
            gas_limit: 50_000,
            ..Default::default()
        }),
        caller,
    );
    let mut trace = Trace::default();
    let result = evm
        .transact_with_inspector(&tx, &mut trace)
        .unwrap()
        .commit();
    assert!(!result.is_success());
    assert_eq!(result.tx_gas_used(), 50_000);
    assert_eq!((trace.calls.get(), trace.ends.get()), (1, 1));
    assert_eq!(installed.calls.get(), 0);
    assert_eq!(
        evm.read_account_info(&caller).unwrap().unwrap().balance,
        U256::from(20)
    );
    assert_eq!(
        evm.read_account_info(&recipient).unwrap().unwrap().balance,
        U256::MAX
    );
    assert!(!evm.transact(&tx).unwrap().commit().is_success());
    assert_eq!((installed.calls.get(), installed.ends.get()), (1, 1));
    factory.set_block(&mut evm, DogeOSSpecId::GALILEO, DogeOSBlockEnv::default());
    assert_eq!(evm.config_spec_id(), DogeOSSpecId::GALILEO);
    assert!(!evm.transact(&tx).unwrap().commit().is_success());
    assert_eq!((installed.calls.get(), installed.ends.get()), (2, 2));
    let trace = evm.clear_inspector().unwrap();
    assert!(evm.inspector().is_none());
    drop(trace);
    assert!(!evm.transact(&tx).unwrap().commit().is_success());
    assert_eq!(
        evm.read_account_info(&caller).unwrap().unwrap().balance,
        U256::from(20)
    );
}

#[test]
fn gas_configuration_keeps_custom_instruction_dispatch() {
    let caller = Address::repeat_byte(0x11);
    let recipient = Address::repeat_byte(0x22);
    // TLOAD is enabled at Curie despite the Shanghai base spec.
    for (spec, success) in [
        (DogeOSSpecId::BERNOULLI, false),
        (DogeOSSpecId::CURIE, true),
    ] {
        let mut db = InMemoryDB::default();
        db.insert_account_info(
            &recipient,
            AccountInfo::default().with_code(Bytecode::new_legacy(Bytes::from_static(&[
                0x60, 0, 0x5c, 0,
            ]))),
        );
        let mut evm = DogeOSFactory::new(20).create(spec, DogeOSBlockEnv::default(), db);
        evm.set_gas_params(evm.version().gas_params);
        let tx = Recovered::new_unchecked(
            transaction(L1Message {
                to: recipient.into(),
                gas_limit: 50_000,
                ..Default::default()
            }),
            caller,
        );
        assert_eq!(evm.transact(&tx).unwrap().discard().is_success(), success);
    }
}

#[test]
fn factory_honors_rpc_version_without_bypassing_value_guards() {
    use dogeos_evm2::l1block::{
        L1_BASE_FEE_SLOT, L1_COMMIT_SCALAR_SLOT, L1_GAS_PRICE_ORACLE_ADDRESS,
        TX_L1_FEE_PRECISION_U256,
    };
    let caller = Address::repeat_byte(0x11);
    let recipient = Address::repeat_byte(0x22);
    let beneficiary = Address::repeat_byte(0x33);
    // Exercise the historical fee check and TsukiV2's combined admission check.
    for spec in [
        DogeOSSpecId::GALILEO,
        DogeOSSpecId::TSUKI_V2,
        DogeOSSpecId::KASEI,
    ] {
        for overflow in [false, true] {
            let mut db = InMemoryDB::default();
            db.insert_account_info(&caller, AccountInfo::default().with_nonce(3));
            db.insert_account_info(
                &recipient,
                AccountInfo::default().with_balance(if overflow { U256::MAX } else { U256::ZERO }),
            );
            db.insert_account_storage(&L1_GAS_PRICE_ORACLE_ADDRESS, &L1_BASE_FEE_SLOT, &U256::ONE);
            db.insert_account_storage(
                &L1_GAS_PRICE_ORACLE_ADDRESS,
                &L1_COMMIT_SCALAR_SLOT,
                &TX_L1_FEE_PRECISION_U256,
            );
            let block = DogeOSBlockEnv {
                basefee: U256::from(100),
                beneficiary,
                ..Default::default()
            };
            let mut version = dogeos_evm2::gas::version(spec, 20);
            let relaxed =
                EvmFeatures::NONCE_CHECK | EvmFeatures::BALANCE_CHECK | EvmFeatures::BASE_FEE_CHECK;
            version.features.remove(relaxed);
            version.gas_params.set(GasId::TxBaseStipend, 22_000);
            let tx = Recovered::new_unchecked(
                transaction(TxLegacy {
                    chain_id: Some(20),
                    nonce: 99,
                    gas_price: 0,
                    gas_limit: 50_000,
                    to: recipient.into(),
                    value: U256::ONE,
                    ..Default::default()
                }),
                caller,
            );
            // The supplied version's chain ID is authoritative, even for a differently configured
            // factory. Re-enabling each relaxed flag must reject this otherwise invalid input.
            let factory = DogeOSFactory::new(1);
            for flag in [
                EvmFeatures::NONCE_CHECK,
                EvmFeatures::BALANCE_CHECK,
                EvmFeatures::BASE_FEE_CHECK,
            ] {
                let mut checked = version;
                checked.features.insert(flag);
                let mut evm = factory.create_with_version(spec, block, db.clone(), checked);
                assert!(evm.validate_tx(&tx).is_err());
            }
            let mut evm = factory.create_with_version(spec, block, db, version);
            assert_eq!(evm.version().chain_id, 20);
            assert_eq!(evm.version().features, version.features);
            assert_eq!(evm.version().gas_params, version.gas_params);
            assert_eq!(evm.config_spec_id(), spec);
            assert_eq!(evm.spec_id(), dogeos_evm2::evm2::SpecId::SHANGHAI);
            assert_eq!(evm.block().basefee, U256::from(100));
            let mut trace = Trace::default();
            let result = if overflow {
                evm.transact_with_inspector(&tx, &mut trace)
                    .unwrap()
                    .commit()
            } else {
                evm.transact(&tx).unwrap().commit()
            };
            assert_eq!(result.is_success(), !overflow);
            assert_eq!(result.tx_gas_used(), if overflow { 50_000 } else { 22_000 });
            if overflow {
                assert_eq!(result.stop, InstrStop::InvalidFEOpcode);
                assert_eq!((trace.calls.get(), trace.ends.get()), (1, 1));
            }
            assert_eq!(
                evm.read_account_info(&recipient).unwrap().unwrap().balance,
                if overflow { U256::MAX } else { U256::ONE }
            );
            let caller_info = evm.read_account_info(&caller).unwrap().unwrap();
            assert_eq!(caller_info.nonce, 4);
            assert_eq!(
                caller_info.balance,
                if overflow { U256::ONE } else { U256::ZERO }
            );
            // The RPC relaxation still reads the oracle and settles its nonzero L1 fee.
            assert_eq!(
                evm.read_account_info(&beneficiary)
                    .unwrap()
                    .unwrap()
                    .balance,
                U256::from(2)
            );
        }
    }
}

#[test]
fn rpc_fee_and_top_up_flags_control_monetary_state_independently() {
    use dogeos_evm2::l1block::{
        L1_BASE_FEE_SLOT, L1_COMMIT_SCALAR_SLOT, L1_GAS_PRICE_ORACLE_ADDRESS,
        TX_L1_FEE_PRECISION_U256,
    };
    let caller = Address::repeat_byte(0x11);
    let recipient = Address::repeat_byte(0x22);
    let beneficiary = Address::repeat_byte(0x33);
    // Nonzero gas price, value, oracle fee and existing beneficiary balance distinguish fee
    // suppression from zero-price execution, and explicit top-ups from phantom reimbursements.
    let cases = [
        // name, fees, top-up, caller balance, overflow, expected stop, final caller, beneficiary
        (
            "eth_call funded",
            false,
            false,
            20,
            false,
            InstrStop::Stop,
            13,
            13,
        ),
        (
            "eth_call unfunded",
            false,
            false,
            3,
            false,
            InstrStop::OutOfFunds,
            3,
            13,
        ),
        (
            "eth_call overflow",
            false,
            false,
            20,
            true,
            InstrStop::InvalidFEOpcode,
            20,
            13,
        ),
        (
            "explicit simulation top-up",
            false,
            true,
            3,
            false,
            InstrStop::Stop,
            100_000,
            13,
        ),
        (
            "charged without top-up",
            true,
            false,
            200_000,
            false,
            InstrStop::Stop,
            157_991,
            42_015,
        ),
        (
            "charged with top-up",
            true,
            true,
            3,
            false,
            InstrStop::Stop,
            58_000,
            42_015,
        ),
    ];
    for spec in [
        DogeOSSpecId::GALILEO,
        DogeOSSpecId::TSUKI_V2,
        DogeOSSpecId::KASEI,
    ] {
        for (name, fees, top_up, initial, overflow, stop, final_caller, final_beneficiary) in cases
        {
            let mut db = InMemoryDB::default();
            db.insert_account_info(
                &caller,
                AccountInfo::default()
                    .with_balance(U256::from(initial))
                    .with_nonce(3),
            );
            db.insert_account_info(
                &recipient,
                AccountInfo::default().with_balance(if overflow {
                    U256::MAX
                } else {
                    U256::from(5)
                }),
            );
            db.insert_account_info(
                &beneficiary,
                AccountInfo::default().with_balance(U256::from(13)),
            );
            db.insert_account_storage(&L1_GAS_PRICE_ORACLE_ADDRESS, &L1_BASE_FEE_SLOT, &U256::ONE);
            db.insert_account_storage(
                &L1_GAS_PRICE_ORACLE_ADDRESS,
                &L1_COMMIT_SCALAR_SLOT,
                &TX_L1_FEE_PRECISION_U256,
            );
            let mut version = dogeos_evm2::gas::version(spec, 20);
            version
                .features
                .remove(EvmFeatures::NONCE_CHECK | EvmFeatures::BALANCE_CHECK);
            version.features.set(EvmFeatures::BALANCE_TOP_UP, top_up);
            version.features.set(EvmFeatures::FEE_CHARGE, fees);
            let mut tx = transaction(TxLegacy {
                chain_id: Some(20),
                nonce: 99,
                gas_price: 2,
                gas_limit: 50_000,
                to: recipient.into(),
                value: U256::from(7),
                ..Default::default()
            });
            if !fees {
                // Native RPC transaction environments need no original signed bytes or
                // compression metadata when both execution and L1 fees are suppressed.
                tx.l1_fee = L1FeeInputs::default();
            }
            let block = DogeOSBlockEnv {
                beneficiary,
                basefee: U256::ONE,
                ..Default::default()
            };
            let mut evm = DogeOSFactory::new(20).create_with_version(spec, block, db, version);
            let result = evm
                .transact(&Recovered::new_unchecked(tx, caller))
                .unwrap()
                .commit();
            assert_eq!(result.stop, stop, "{name} at {spec:?}");
            assert_eq!(
                result.tx_gas_used(),
                if overflow { 50_000 } else { 21_000 },
                "{name} at {spec:?}"
            );
            let sender = evm.read_account_info(&caller).unwrap().unwrap();
            assert_eq!(
                (sender.balance, sender.nonce),
                (U256::from(final_caller), 4),
                "{name} at {spec:?}"
            );
            assert_eq!(
                evm.read_account_info(&beneficiary)
                    .unwrap()
                    .unwrap()
                    .balance,
                U256::from(final_beneficiary),
                "{name} at {spec:?}"
            );
            let expected_recipient = if overflow {
                U256::MAX
            } else if result.is_success() {
                U256::from(12)
            } else {
                U256::from(5)
            };
            assert_eq!(
                evm.read_account_info(&recipient).unwrap().unwrap().balance,
                expected_recipient,
                "{name} at {spec:?}"
            );
            assert_eq!(
                evm.ext().l1_block_info().l1_base_fee,
                if fees { U256::ONE } else { U256::ZERO },
                "{name} at {spec:?}"
            );
        }
    }
}

#[test]
fn witness_authorization_count_includes_invalid_duplicates_and_resets() {
    use alloy_eips::eip7702::{Authorization, SignedAuthorization};
    struct CountAuthorizations {
        expected: Rc<Cell<usize>>,
        calls: Rc<Cell<usize>>,
    }
    impl Inspector<DogeOSTypes> for CountAuthorizations {
        fn inspector_config(&self) -> InspectorConfig {
            InspectorConfig::without_steps()
        }

        fn call(
            &mut self,
            frame: &mut Interpreter<'_, '_, DogeOSTypes>,
            _: &mut Message<DogeOSTypes>,
        ) -> Option<MessageResult<DogeOSTypes>> {
            assert_eq!(
                frame.host().tx_env().ext.authorization_list_len,
                self.expected.get()
            );
            self.calls.set(self.calls.get() + 1);
            None
        }
    }
    let recipient = Address::repeat_byte(0x22);
    let caller = Address::repeat_byte(0x11);
    // Invalid parity guarantees no recovered authority or refund. Duplicating it must still
    // reserve three designation-sized entries, whether signed or externally cached.
    let invalid = SignedAuthorization::new_unchecked(
        Authorization {
            chain_id: U256::from(20),
            address: recipient,
            nonce: 0,
        },
        2,
        U256::ONE,
        U256::ONE,
    );
    let payload = TxEip7702 {
        chain_id: 20,
        to: recipient,
        gas_limit: 200_000,
        authorization_list: vec![invalid.clone(), invalid.clone(), invalid],
        ..Default::default()
    };
    let envelopes = [
        DogeOSEnvelope::from(payload.clone()),
        DogeOSEnvelope::from(LazyTxEip7702::from_cached_recovered_authorizations(
            payload,
            vec![None; 3],
        )),
    ];
    for envelope in envelopes {
        let spec = DogeOSSpecId::TSUKI_V2;
        let mut version = dogeos_evm2::gas::version(spec, 20);
        version.features.remove(
            EvmFeatures::NONCE_CHECK
                | EvmFeatures::BALANCE_CHECK
                | EvmFeatures::BALANCE_TOP_UP
                | EvmFeatures::FEE_CHARGE,
        );
        let mut evm = DogeOSFactory::new(20).create_with_version(
            spec,
            DogeOSBlockEnv::default(),
            InMemoryDB::default(),
            version,
        );
        let expected = Rc::new(Cell::new(3));
        let calls = Rc::new(Cell::new(0));
        evm.set_inspector(CountAuthorizations {
            expected: Rc::clone(&expected),
            calls: Rc::clone(&calls),
        });
        evm.set_inspect_system_calls(true);
        let tx = Recovered::new_unchecked(transaction(envelope), caller);
        let result = evm.transact(&tx).unwrap().commit();
        assert!(result.is_success());
        assert_eq!(evm.tx_env().ext.authorization_list_len, 3);
        assert_eq!(evm.tx_env().ext.authorization_refund, 0);

        expected.set(0);
        let l1 = Recovered::new_unchecked(
            transaction(L1Message {
                to: recipient.into(),
                gas_limit: 50_000,
                ..Default::default()
            }),
            caller,
        );
        assert!(evm.transact(&l1).unwrap().commit().is_success());
        assert_eq!(evm.tx_env().ext.authorization_list_len, 0);

        expected.set(3);
        assert!(evm.transact(&tx).unwrap().commit().is_success());
        expected.set(0);
        assert!(
            evm.system_call(dogeos_evm2::SystemTx::new(recipient, Bytes::new()))
                .unwrap()
                .discard()
                .is_success()
        );
        assert_eq!(evm.tx_env().ext.authorization_list_len, 0);
        assert_eq!(calls.get(), 4);
    }
}

#[test]
#[should_panic(expected = "runtime version must preserve DogeOS fork features")]
fn factory_rejects_incompatible_protocol_features() {
    let spec = DogeOSSpecId::TSUKI_V2;
    let mut version = dogeos_evm2::gas::version(spec, 20);
    version.features.insert(EvmFeatures::EIP8037);
    DogeOSFactory::new(20).create_with_version(
        spec,
        DogeOSBlockEnv::default(),
        InMemoryDB::default(),
        version,
    );
}

#[test]
#[should_panic(expected = "max refund quotient must be non-zero")]
fn factory_validates_native_version_invariants() {
    let spec = DogeOSSpecId::TSUKI_V2;
    let mut version = dogeos_evm2::gas::version(spec, 20);
    version.gas_params.set(GasId::MaxRefundQuotient, 0);
    DogeOSFactory::new(20).create_with_version(
        spec,
        DogeOSBlockEnv::default(),
        InMemoryDB::default(),
        version,
    );
}

#[cfg(feature = "reth")]
#[test]
fn reth_transaction_mutations_are_available_through_the_trait() {
    use alloy_eips::eip2930::AccessList;
    use reth_evm::execute::TransactionEnvMut;
    fn mutate(tx: &mut impl TransactionEnvMut) {
        tx.set_gas_limit(80_000);
        tx.set_access_list(AccessList::default());
    }
    let mut tx = transaction(TxLegacy::default());
    mutate(&mut tx);
    assert_eq!(tx.gas_limit(), 80_000);
    assert!(matches!(tx.envelope, DogeOSEnvelope::Eip2930(_)));
}
