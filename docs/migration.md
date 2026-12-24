# Migration coverage

The execution source is [DogeOS69/dogeos-revm at tsuki-v0.13](https://github.com/DogeOS69/dogeos-revm/tree/516ff663b2fb2503dba8ef6b0d667f16334ac05a), commit 516ff663b2fb2503dba8ef6b0d667f16334ac05a.

The Kasei branch uses Hegotá devnet-1 with the DogeOS checked CREATE and frame fee patches.
The [manifest](../Cargo.toml) pins the interpreter, its macros, Alloy, EIPs,
reth-core and the optional Reth integration. Consumers must repeat the root
Cargo patches so these crates share the same transaction and interpreter types.

| Source module | Adapter or evm2 entry point | Ported rules |
| --- | --- | --- |
| spec | src/spec.rs, src/builder.rs | Forks 1 through 10, case-sensitive names, Shanghai baseline, TsukiV2 as the default. The caller selects the active fork. |
| gas | src/gas.rs | Euclid adds the 25,000 authorization charge and 12,500 refund. Feynman adds the 21,000 calldata floor base and 10 gas per token, with one token for zero and four for nonzero bytes. Tsuki sets the 2²⁴ ordinary transaction cap. |
| instructions | src/instructions.rs | Curie enables BASEFEE, TLOAD, TSTORE and MCOPY. Galileo enables CLZ. DIFFICULTY pushes zero, and SELFDESTRUCT halts as not activated. BLOCKHASH checks the last 256 ancestors, hashes the chain ID and number before Feynman, then uses the EIP-2935 ring buffer for 20 gas through Tsuki. The pre-TsukiV2 path warms the history account and, if account info already exposes an EIP-7702 designation, follows it. See [Historical BLOCKHASH on canonical DogeOS](#historical-blockhash-on-canonical-dogeos). TsukiV2 charges 120 gas total for a warm slot or 2,120 for a cold slot. It shares slot warmth with SLOAD and access lists, rolls it back with the enclosing frame, and leaves the history account's warmth alone. |
| l1block | src/l1block.rs | Reads the active state overlay without warming the oracle or its slots. Carries forward pre-Curie calldata, Curie blob, Feynman compression-penalty, and Galileo compressed-size formulas. Caps the fee at 64 bits before Tsuki and 96 bits from Tsuki. |
| chain | src/chain.rs | Stores the most recent oracle snapshot and the fork that initialized the system-call prewarm set. |
| handler | src/handler.rs | Registry and sender checks for legacy, 2930, 1559, and Euclid 7702. Reads the oracle before sender validation. Through Tsuki, ordinary checks and the effective gas charge precede the L1 fee check against the remaining balance. TsukiV2 checks maximum gas payment plus value plus the L1 fee against the original balance using checked arithmetic. Authorization effects survive frame revert. The beneficiary receives full effective gas price times settled gas plus the L1 fee. |
| handler, transaction | src/handler.rs, src/transaction.rs | L1 messages skip the ordinary cap and nonce comparison. They still check the block limit, intrinsic gas and the Feynman calldata floor on admission. From Euclid, insufficient value is handled as a first-frame OutOfFunds result. The receipt uses spent gas with no floor clamp or gas refund. The L1 fee oracle, sender gas charge, reimbursement, and beneficiary settlement are bypassed. Recovered messages carry the authenticated sender and calldata. |
| transaction | src/transaction.rs | Typed 2718 dispatch and signed RLP plus compression inputs. The custom transaction kind is the L1 message. Blob transactions have no registry entry because the mapped spec is Shanghai. An ordinary non-frame transaction from the reserved system sender retains the source's L1-fee exemption. |
| system_call | src/system_call.rs, DogeOSEvm::system_call, evm2 Evm::system_call | Calls the supplied system address and calldata with the system gas budget. Skips transaction validation, nonce changes, and fees. The default caller is the canonical system address. The adapter carries the initialized precompile warm set into the call and checks child value transfers. |
| builder, evm, exec | src/builder.rs, src/evm.rs, src/value_guard.rs, native evm2 ExecutedTx | Creates a guarded interpreter with a downstream database and optional inspector. Checks recipient balance overflow before native CALL, CREATE and CREATE2 transfers. Fork changes keep accepted state. Callers can accept, stream, detach or discard state changes and use the same pipeline with owned or borrowed inspectors. |
| precompile/addresses, precompile/mod | src/precompile/addresses.rs, src/precompile/mod.rs | Starts with addresses 1–9. SHA-256 halts on Shanghai and enables at Bernoulli. RIPEMD-160 halts before Tsuki, then accepts at most 32 bytes. BLAKE2F remains registered and halts at every fork. P256VERIFY activates at Euclid and changes to Osaka pricing at Galileo. Newly active addresses are prewarmed. |
| precompile/hash, precompile/blake2, precompile/bn254, precompile/modexp | src/precompile/mod.rs, evm2 precompile implementations | BN254 pairing accepts at most 768 bytes before Feynman, then uses unrestricted Istanbul pairing. MODEXP limits each declared operand length to 32 bytes before Galileo, then uses Osaka pricing with its 1,024-byte limit and the source's error ordering. Cryptographic operations use evm2's provider. |
| precompile/transfer | src/precompile/transfer.rs | Tsuki activates the native DOGE transfer at 0xfd. It checks static context, direct call, caller, gas and the 96-byte ABI input. Insufficient funds or receiver overflow revert with 9,000 gas consumed. A database failure aborts execution. Balance changes and warming are journaled. |

## Kasei frame transactions

Kasei retains the TsukiV2 gas schedule and checked CREATE behavior. It adds
EIP-8141 frame execution, EIP-7851 self-delegation and EIP-8151 recovery rules.
The native interpreter runs the proof and approval frames. The adapter registers
the devnet-1 opcodes, including `VOUCH` and memory-based `HASCLAIM`, and rejects
frame blobs. Block access lists and SELFDESTRUCT remain disabled.
Starting at Kasei, delegation to an address in the active DogeOS precompile
table executes empty code. Direct calls retain their existing behavior.
Default-account sender operations use one-byte selectors for delegation
(`0x00`), key installation (`0x01`) and vouch (`0x02`).

The signed fee budget covers execution, state gas and the fixed L1 fee. Approval
escrows funds from the payer, who can differ from the sender during block
execution. Only the sender nonce advances. The beneficiary receives the base
fee, capped tip and L1 fee. Simulations with balance checks and top-ups disabled
can collect less than the fixed fee. In this case the beneficiary receives only
the amount collected. Prefix validation discards all balance and nonce changes.

## Downstream responsibilities

The crate takes evm2 database and state-sink interfaces. A downstream block executor supplies the correct pre-state, canonical block environment, fork, transaction type, validated signer or aliased L1 sender, and original signed bytes and compression metadata. It runs the system calls at the chain's existing activation points and accepts state changes transaction by transaction. Ethereum blob transactions, sender recovery, L1-origin validation, compression, and system contract deployment are performed outside this adapter. Reth and stateless block verifier wiring belongs in the consuming repositories.

## Historical Reth v2.11.0 compatibility

These pins and patch instructions apply only to the pre-Kasei release.

The adapter targets the dependency family in official Reth v2.11.0 (upstream commit
`b9abbcc1b982755baa9021e6874e2e58936ca65f`). It pins Alloy consensus/EIPs to 2.5.0
and primitives to 1.6.1. Reth declares evm2 under the alloy-rs URL and patches it to the
DaniPopes pre-transfer URL at `66687c18b34d3bdbb899f5eb7605070615c03475`.
This adapter directly depends on that resolved DaniPopes source for both evm2 and its macros.

A consuming node must retain the following root patch. Dependency crate patches are ignored
by Cargo; the same commit under two URLs produces distinct Rust types without this patch.

```toml
[patch."https://github.com/alloy-rs/evm2"]
evm2 = { git = "https://github.com/DaniPopes/evm2", rev = "66687c18b34d3bdbb899f5eb7605070615c03475" }
```

Consumers using Reth inspectors or JIT must carry the corresponding `evm2-inspectors` and
`evm2-jit` entries from Reth's root patch at the same revision. The Reth integration also
requires the release's `reth-core` patches at
`275ce4cf5befeb9f1e8acd935ff2882d2d25fc61`: `reth-codecs`, `reth-codecs-derive`,
`reth-primitives-traits`, and `reth-zstd-compressors`. Published crates.io 0.8.2 primitives
still use revm types and cannot substitute for that evm2 revision. This manifest carries
those patches for standalone verification; the node must carry them at its own root.

The optional `reth` feature implies `std` and adds `TransactionEnvMut` for
`DogeOSTransaction`. The dependency selects `tag = "tsuki-v0.14.4-reth-v2.11.0"`,
locked to `0d49e1a7227e1ec938ed67cbfbe3656061693c54`. The tagged commit
adds only `UPSTREAM_PATCHES.md` changes to the merged PR #26 revision
`a5c9d8806d2aba65b95154dcc3d512ec92bf1fe5`. The queue is based
directly on pristine upstream v2.11.0
(`b9abbcc1b982755baa9021e6874e2e58936ca65f`). Consumers enabling the Reth
feature must select the same tag and locked commit to share Reth trait and
type identities. Reth remains outside the default and no-default-feature library
build graphs.

## Adapter interfaces

`DogeOSEnvelope`, `DogeOSTransaction`, and `L1Message` implement Alloy `Transaction`.
Ordinary envelopes delegate fee and authorization access to their consensus/lazy payloads.
L1 messages retain type `0x7e`, no transaction nonce (reported as zero), no gas price or
priority fee, zero effective fee, and their existing optional chain ID, call/create kind,
value, input, and execution access list. They still execute through the dedicated L1 handler.

Gas-limit, nonce, and access-list mutation retain the original signed bytes and compression
metadata. EIP-7702 mutation also retains cached authorities. Setting a legacy access list
upgrades the execution payload to EIP-2930 like Reth's simulation setter, using chain ID
zero when the legacy payload had none. L1 nonce mutation is a no-op. The release's
`TransactionEnvMut` trait contains only gas-limit and access-list setters; `set_nonce` is
an inherent adapter method. Recovery/conversion traits for node-specific envelopes remain
in the consuming protocol-types crate.

The older interpreter retains the frame hooks, untracked overlay reads, journaled account
handles, and borrowed-inspector path needed by the A2 guard. Its settlement struct additionally
requires `state_refund`, set to zero because DogeOS's Shanghai baseline never enables EIP-8037.
It has no mutable gas-parameter accessor: `DogeOSEvm::set_gas_params` replaces the active
configuration between transactions while preserving the selected DogeOS instruction table,
features, block, accepted state, registry, precompiles, and composed inspector. This replaces
the A2 facade's `gas_params_mut` method. Precompile identifiers, membership checks, and
relocation are exposed without exposing raw-host execution.

`DogeOSFactory::create_with_version(spec, block, database, version)` accepts the resolved
native Reth environment version for RPC simulation. Start from the selected fork's factory
execution version. The supplied chain ID is authoritative, even if it differs from the factory's
default; gas parameters, limits, and runtime control flags are retained. The factory validates
protocol feature bits against the DogeOS fork, retains its Shanghai base instruction selection,
registry and precompiles, and always installs the guarded facade. Because `Version` contains no
spec ID, this validation compares the protocol feature bits while allowing the interpreter's
validation, balance top-up, fee-charge, and log-collection controls. Native `Version::assert_valid`
still rejects an invalid refund divisor; native configuration clamps the memory limit to u32.

For RPC execution with `BALANCE_CHECK` disabled, both TsukiV2's combined payment admission
and the historical L1-fee balance check are relaxed. `BALANCE_TOP_UP` independently controls
whether the sender receives a simulated max-payment balance, extended by the L1 fee when fees
are charged. With top-ups disabled, an unfunded value transfer fails natively without minting
its value. Disabling `FEE_CHARGE` suppresses both execution gas and L1 data fees: no oracle read or L1 fee
input is required, and monetary reimbursement and beneficiary reward are skipped. Gas usage
and gas refunds are still calculated for the execution result. These controls follow the pinned
interpreter's `validate_sender_and_bump_nonce`, `charge_upfront`, and `default_settle_gas`
semantics, with DogeOS's full-price beneficiary reward and L1 fee retained when charging is on.
The default validation path and canonical fee and balance rules are unchanged. Regression tests
cover each relaxed nonce, balance and base-fee flag, nonzero L1 fees, overridden gas pricing,
chain ID, inspector composition, and overflow at Galileo and TsukiV2.

`DogeOSTxEnv::authorization_list_len` exposes the raw authorization entry count before the
first frame, including invalid and duplicate entries. Witness consumers use it to reserve 23
designation bytes per entry; the count is independent of successful recovery and the gas
refund. L1 messages and system calls reset it to zero. This is runtime metadata only.

The node's local Reth EVM wrapper must delegate transaction, borrowed-inspector, and system-call
execution to `DogeOSEvm`, and use its overlay/state methods for persistence. Constructing a raw
`Evm<DogeOSTypes>` bypasses the mandatory guard installation and is not a compatible integration.

## Frame value transfer guard

The `DogeOSEvm` facade installs the DogeOS preflight hook for top-level calls and creates, for child CALL / CREATE / CREATE2 frames, and for execution under system calls. The check reads current balances from the overlay without warming either account. It passes through depth, insufficient funds, creator nonce overflow and creation collisions to the native frame runner. When a creation fails specifically on balance overflow, the nested creator nonce increments and the destination warms as in native create preparation. Both changes remain subject to the enclosing frame's rollback.

Recipient overflow returns an exceptional halt with all frame execution gas spent, zero frame refund, empty output and no created address. A parent CALL or CREATE receives a zero result. The check runs before either balance changes, avoiding the legacy CALL path's unjournaled sender debit on overflow. Native DOGE transfers through the 0xfd precompile retain their own overflow check and revert behavior.

### Geth comparison

At Geth master commit `91bc0a9482cbab7c2f05696eb73dd4b9a0fea5b1`, `CanTransfer` checks only the sender's available balance. `Transfer` calls `SubBalance` before `AddBalance`. The recipient addition uses `uint256.Int.Add`, which wraps modulo 2^256, and `SetBalance` journals the previous balance. Both balance changes are journaled and roll back if an enclosing frame fails and reverts its snapshot. [Transfer](https://github.com/ethereum/go-ethereum/blob/91bc0a9482cbab7c2f05696eb73dd4b9a0fea5b1/core/evm.go#L136), [balance update](https://github.com/ethereum/go-ethereum/blob/91bc0a9482cbab7c2f05696eb73dd4b9a0fea5b1/core/state/state_object.go#L485).

CALL and CREATE invoke `Transfer` on their value-transfer paths and continue execution in the absence of other errors. Recipient overflow causes neither an exceptional halt nor the resulting loss of all remaining frame gas. [CALL](https://github.com/ethereum/go-ethereum/blob/91bc0a9482cbab7c2f05696eb73dd4b9a0fea5b1/core/vm/evm.go#L294), [CREATE](https://github.com/ethereum/go-ethereum/blob/91bc0a9482cbab7c2f05696eb73dd4b9a0fea5b1/core/vm/evm.go#L624).

| Implementation | CALL sender balance | CALL recipient balance | CALL outcome on recipient overflow |
| --- | --- | --- | --- |
| Pinned revm | Debited | Unchanged | Exceptional halt |
| dogeos-evm2 | Unchanged | Unchanged | Exceptional halt |
| Geth | Debited | Wraps modulo 2^256 | Continues absent other errors |

The table covers CALL only. The legacy revm CREATE path had no sender-debit defect on overflow. These cases use synthetic balances near the U256 limit, beyond the supply reachable in canonical state. The Geth comparison is based on source inspection only. Geth was not run against the fixtures. Pinned revm remains the baseline for the 278-fixture suite.

The pinned evm2 reports these halts as `InstrStop::InvalidFEOpcode` in results and traces. It classifies the stop as an exceptional halt with `is_out_of_gas()` false. Transaction-level settlement still uses the DogeOS handler.

Trusted user hooks receive messages before the guard. Their modifications to the message feed the guard, and an override keeps evm2's behavior of skipping native frame execution. User callbacks can access the raw host as trusted instrumentation. A callback that starts execution on that host still gets guarded value transfers, with callbacks to the same user inspector suppressed until the original callback returns. The guard alone requests no instruction step hooks. System-call tracing stays opt-in.

## Historical BLOCKHASH on canonical DogeOS

Canonical DogeOS genesis predeploys the EIP-2935 history account at `0x0000f90827f1c53a10cb7a02335b175320002935` with ordinary contract bytecode (`HISTORY_STORAGE_CODE`) and nonce 1. The EIP-7702 authorization handler rejects accounts with nonempty code unless that code is already a delegation designation, and DogeOS disables SELFDESTRUCT.

In valid canonical chain state, the history account therefore retains ordinary code. Whether that code is cached cannot affect delegation-target warming during historical BLOCKHASH. Artificial state overrides and custom genesis configurations that replace the history code fall outside this reasoning. The canonical DogeOS migration requires no upstream cache change or local cache tracking for this path.

## Pinned evm2 API limits

- EIP-7702 refunds are included in settlement and exposed as `DogeOSTxEnv::authorization_refund`. This evm2 revision has no transaction-wide inspector refund-counter API; instruction tracers see frame-local refunds and must account for pre-execution authorization refunds themselves. The fixtures compare settled gas and balances and do not inspect the tracer.
- evm2 represents memory ranges using u32, while the source's default build imposes no explicit hard cap.

## Execution spec fixtures

This identity-only pin update does not rerun the recorded adapter tests or fixture suite.
Those results were recorded with Reth pin `d0413bccbc0c08829ae42f4d9bc65d8ddddedb51`. The new
Reth pin has identical code, configuration and test blobs to former head
`37ceb59e2716219d0ae1246285f7c850c3f9fc05`; only its audit document differs.

The [pinned DogeOS execution specs](https://github.com/DogeOS69/dogeos-execution-specs/tree/f368c0abf9953f53ac44a29da8406de40271a8fa) provide 252 transaction, four sequence, and 22 standalone L1 fee fixtures across the nine DogeOS forks. The `execution-specs` example uses `DogeOSFactory` and the guarded transaction path. The v1 protocol permits a null `chain_id` for typed EIP-2930, EIP-1559, and EIP-7702 transactions. Their consensus envelope types require a chain ID, so the example exits with an adapter error for that input. The pinned suite provides a chain ID for every typed transaction.

The exact result is **269 matches, nine known differences, zero unexpected differences**. Each of the following cases occurs at Galileo, Tsuki, and TsukiV2. All other fields match, including gas in the nine overflow cases.

| Case | Fields that differ from the reference |
| --- | --- |
| Top-level CALL to a recipient whose balance would overflow | Halt reason changes from `overflow_payment` to `invalid_fe_opcode`. The sender keeps the attempted value, leaving a balance of 70,000 instead of 69,993. |
| Child CALL to a recipient whose balance would overflow | The calling contract keeps the attempted value, leaving a balance of 20 instead of 13. |
| Top-level CREATE whose destination balance would overflow | Halt reason changes from `overflow_payment` to `invalid_fe_opcode`. |

The EIP-7702 settlement cases match the full 12,500 gas refund, the capped 9,200 gas refund, and the calldata floor case with 61,000 gas used and zero effective refund. The fixtures cover transaction execution and fee accounting. Full block processing, historical replay, and trace output require separate verification.

Use the [README commands](../README.md#execution-fixtures) to run the CI check locally. The [checker](../scripts/check-execution-specs.py) verifies the pinned manifest and applies the expected field changes only after checking their original values. A change on any other field, or the disappearance of an expected change, fails the check.

To see the strict comparison against the original fixtures, run the upstream runner from the pinned checkout:

```sh
cd target/execution-specs
python3 -B -m spec.runner check --adapter "$(pwd)/../debug/examples/execution-specs"
```

The strict command exits with nine failures for the overflow cases above.
