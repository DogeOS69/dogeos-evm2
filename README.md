# dogeos-evm2

DogeOS execution rules on the evm2 interpreter. The fork selector starts from Shanghai and applies the historical DogeOS rules through TsukiV2. The block executor supplies the active fork, authenticated sender, original signed transaction encoding, and fork-specific compression inputs.

## Kasei experiment branch

`codex/kasei-pq` uses Reth `hegota-devnet-1`
at `5e8d676ad52e5846bf3775040c1975576bb1d055` with the signing fix
from [Reth #29405](https://github.com/paradigmxyz/reth/pull/29405). The upstream HASCLAIM
fix applies to both execution and inspection. Its `reth` feature pins
`DogeOS69/reth` at `ed30062414e817fdbc46db7c5bd2f68fbc5b2a5b`. Consumers must carry
the matching root Cargo patches. No sibling checkout is required.

`DogeOSSpecId::KASEI` (numeric ID 10, name `kasei`) adds only EIP-8141,
EIP-7851 and EIP-8151 to TsukiV2. It enables frame transactions with direct
leanSPHINCS verification, self-delegation and ECDSA retirement. The default remains
TsukiV2. The node supplies the activation schedule. Blobs, block access lists,
KZG, BLS12-381 and EIP-8288 remain disabled.

Frame intrinsic gas starts at 12,000. Both signed fee fields must fit in
128 bits. Proof signing sets the elision bit (0x40) and substitutes the
four-byte big-endian witness length for the witness. Regenerate signatures
made with the previous devnet-1 encoding.

The devnet-1 frame verifier accepts a length-prefixed leanSPHINCS claim with a
40-byte public key and a 40-byte message. A zero message selects the transaction's
`signing_hash_40()`. The verifier costs 23,500 gas plus 100 for frame entry.
Kasei enables `VOUCH` at 100 gas and charges `SETSELFDELEGATE` a 100-gas read
plus 9,000 gas when the delegation changes.

Frame transactions charge execution and DA fees to their approved payer. The DA
fee is reserved inside the signed `max_fee` budget. A sponsor can pay both fees
without debiting the sender. The beneficiary receives the execution fee and DA fee under DogeOS
fee rules. Prefix validation uses the same fee hook and discards its state writes.
Reth enforces sender-only payments in the public pool. Block execution supports
sponsored transactions.
The native interpreter fee extension is pinned to `DogeOS69/evm2` at
`17d1e9e388749f5891223e435de67f18f3e28a7f`.

The Kasei tests cover activation, sponsored execution, DA budget rejection, real
leanSPHINCS signatures, blob rejection and retirement of outer ECDSA authorization.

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

## Historical Reth v2.11.0 integration

The following records the pre-Kasei baseline. Current experimental source pins
are listed above and in Cargo.toml.

The adapter pins evm2 and its macros to the Reth v2.11.0 release revision
`66687c18b34d3bdbb899f5eb7605070615c03475`, with Alloy consensus/EIPs 2.5.0 and
primitives 1.6.1. Both evm2 dependencies use `https://github.com/DaniPopes/evm2`,
the resolved source of Reth's root patch. Consumers must apply that same evm2 patch at their
workspace root so Reth and this adapter share one interpreter type family; matching commits
under different Cargo source URLs alone is insufficient. See the [source pins and consumer
patches](docs/migration.md#reth-v2110-compatibility).

`DogeOSTransaction` and `DogeOSEnvelope` implement Alloy's `Transaction`. The optional `reth`
feature enables `std` and implements Reth's `TransactionEnvMut` for `DogeOSTransaction`.
Its Reth dependency selects `tag = "tsuki-v0.14.4-reth-v2.11.0"`, locked to
`0d49e1a7227e1ec938ed67cbfbe3656061693c54`. That release adds the branch
reference documentation to merged PR #26 at
`a5c9d8806d2aba65b95154dcc3d512ec92bf1fe5`. The patch queue is based directly
on upstream v2.11.0 (`b9abbcc1b982755baa9021e6874e2e58936ca65f`).
The default and `--no-default-features --lib` builds exclude Reth.

The node supplies its own Reth EVM wrapper and block executor around `DogeOSEvm`.
Construct it with `DogeOSFactory::create_with_version(spec, block, database, version)` to
apply RPC runtime settings. Start from the factory's DogeOS execution version for that fork;
protocol feature bits must still match, while chain ID, gas parameters, limits, and RPC controls
come from the supplied version. The factory always installs DogeOS opcodes, handlers,
precompiles, and the value-transfer guard.
Use `set_gas_params` for between-transaction gas updates; the pinned interpreter has no
`gas_params_mut` API. No raw-host execution path is needed for the Reth wrapper.

The merged Reth revision includes header-transform cancellation and rewind
persistence error handling added after the previous pin `c493a31`. This
adapter's locked package versions and dependency edges are preserved. The
tagged commit differs from the merged revision only in `UPSTREAM_PATCHES.md`.
The recorded adapter tests and fixture results below used Reth
`d0413bccbc0c08829ae42f4d9bc65d8ddddedb51` and predate the merged pin.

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

DogeOS rules were ported from [dogeos-revm tsuki-v0.13](https://github.com/DogeOS69/dogeos-revm/tree/516ff663b2fb2503dba8ef6b0d667f16334ac05a), a DogeOS adaptation of Scroll's Scroll REVM project. The interpreter is pinned to [evm2 at 66687c18](https://github.com/alloy-rs/evm2/tree/66687c18b34d3bdbb899f5eb7605070615c03475), matching Reth v2.11.0. The source projects declare MIT OR Apache-2.0. This crate is available under the same terms.
