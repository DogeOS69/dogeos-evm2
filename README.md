# dogeos-evm2

DogeOS execution rules on the evm2 interpreter. The fork selector starts from Shanghai and applies the historical DogeOS rules through TsukiV2. The block executor supplies the active fork, authenticated sender, original signed transaction encoding, and fork-specific compression inputs.

## Integration

The example uses an in-memory database and a synthetic recovered transaction. Its inputs demonstrate the API. A block executor supplies authoritative state and the original transaction bytes.

```rust,no_run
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
```

- Implement evm2's database interface for canonical state reads. Wrap a typed database in evm2's Db adapter. Code and fee-oracle storage must be available at the selected state.
- Resolve each executed transaction with commit, commit_with, discard, or detach. Commit accepts writes into the EVM overlay. Use a state change sink or detached state to persist writes in the downstream database. Accepted oracle writes are visible to later transactions.
- `DogeOSFactory` returns a `DogeOSEvm` with checked frame value transfers. The guard composes with an owned inspector installed by `set_inspector` or a borrowed inspector passed to `transact_with_inspector`. A recipient balance overflow halts the frame, consumes its execution gas, and leaves the transfer unapplied. The result and trace use the existing `InvalidFEOpcode` stop label.
- Use the original signed envelope encoding for L1 fees. Feynman takes the ratio scaled by 1e9. Galileo and later take the compressed size capped at the original size. Compression and L1 message authentication are block-executor responsibilities.
- Construct L1 messages with L1Message and a recovered wrapper holding the authenticated or aliased sender. The adapter executes the supplied message and applies the L1 message exemptions.
- Run protocol calls through `DogeOSEvm::system_call` or `execute_dogeos_system_call` with `SystemTx::new` and, when needed, `with_caller`. Both run the transfer guard and use `set_inspect_system_calls(true)` to opt in to user tracing. The downstream executor supplies the deployed system contract, invocation order, and calldata. Populate the EIP-2935 history contract before relying on historical BLOCKHASH.
- Use DogeOSFactory::set_block for fork transitions on a retained EVM. A new EVM or a new database is needed to change the starting state independently of the accepted overlay.

See the [migration coverage](docs/migration.md) for source mapping, integration details, and upstream limitations.

## Execution fixtures

Run the pinned DogeOS v1 fixture suite using Python 3.10+ and the Rust toolchain specified in this repository.

```sh
git clone https://github.com/DogeOS69/dogeos-execution-specs.git target/execution-specs
git -C target/execution-specs checkout --detach f368c0abf9953f53ac44a29da8406de40271a8fa
cargo build --locked --example execution-specs
python3 scripts/check-execution-specs.py \
  --specs target/execution-specs \
  --adapter target/debug/examples/execution-specs
```

The suite compares transaction, sequence, and standalone L1 fee results. Of the 278 fixtures, 269 match the golden results exactly and nine have known differences in balance overflow handling. The checker verifies every field and requires all 12 of those differences to match their recorded values. See [fixture coverage and differences](docs/migration.md#execution-spec-fixtures).

## Source and license

DogeOS rules were ported from [dogeos-revm tsuki-v0.13](https://github.com/DogeOS69/dogeos-revm/tree/516ff663b2fb2503dba8ef6b0d667f16334ac05a), a DogeOS adaptation of Scroll's Scroll REVM project. The interpreter is pinned to [alloy-rs/evm2 at 1f79389](https://github.com/alloy-rs/evm2/tree/1f79389deb300aa8b3257ade03c7e773ee865fc3). The source projects declare MIT OR Apache-2.0. This crate is available under the same terms.
