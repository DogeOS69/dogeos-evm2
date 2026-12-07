use dogeos_evm2::{
    DogeOSBlockEnv, DogeOSFactory, DogeOSSpecId, DogeOSTransaction, DogeOSTypes, L1FeeInputs,
    Recovered, TxLegacy,
    evm2::{
        Inspector,
        evm::{AccountInfo, InMemoryDB},
        interpreter::Interpreter,
        registry::HandlerResult,
    },
    primitives::{Address, Bytes, TxKind, U256},
};

#[derive(Default)]
struct Counter(usize);

impl Inspector<DogeOSTypes> for Counter {
    fn step(&mut self, _interp: &mut Interpreter<'_, '_, DogeOSTypes>) {
        self.0 += 1;
    }
}

fn main() -> HandlerResult<()> {
    let caller = Address::repeat_byte(0x11);
    let recipient = Address::repeat_byte(0x22);
    let mut db = InMemoryDB::default();
    db.insert_account_info(
        &caller,
        AccountInfo::default().with_balance(U256::from(1_000_000)),
    );

    let factory = DogeOSFactory::new(1);
    let mut evm = factory.create(DogeOSSpecId::TSUKI_V2, DogeOSBlockEnv::default(), db);

    // A demonstration payload and sender. In production, recover the sender and supply the signed
    // envelope's original bytes and compression inputs.
    let payload = TxLegacy {
        chain_id: Some(1),
        gas_limit: 21_000,
        gas_price: 1,
        to: TxKind::Call(recipient),
        value: U256::from(10),
        ..TxLegacy::default()
    };
    let fee_inputs = L1FeeInputs {
        rlp_bytes: Some(Bytes::from_static(&[0xc0])),
        compressed_size: Some(1),
        ..L1FeeInputs::default()
    };
    let tx =
        DogeOSTransaction::from_recovered(Recovered::new_unchecked(payload, caller), fee_inputs);
    let mut inspector = Counter::default();
    let result = evm.transact_with_inspector(&tx, &mut inspector)?.commit();
    println!(
        "gas used: {}, interpreter steps: {}",
        result.tx_gas_used(),
        inspector.0
    );
    Ok(())
}
