# compound-v3/balance-state

A single RPC-free `map_events` reads Firehose Extended blocks and emits
**`evm.balance_state.v1.Events`** ([contract](../../docs/balance-state-contract.md))
for explicitly qualified Compound III (Comet) market epochs. It does not
emit `evm.balances.v1`; the market's observable `balanceOf` / `borrowBalanceOf`
is evaluated by the consumer from the rows below at a canonical block clock,
with the exact model of the former [`conformance::comet`](https://github.com/pinax-network/substreams-evm-balances/blob/6dade8957887c0c278cfa8da6bef61b9cc22f534/conformance/src/comet.rs)
(removed with the host tools on 2026-10-03).

## What is emitted

| Table | Row | Source |
| --- | --- | --- |
| `HolderBasis` (`SIGNED_PRINCIPAL`) | the signed int104 `UserBasic.principal` (low 104 bits, two's complement) before the first and after the last write of the block, for **every** written `userBasic` word (a write that only moves the tracking fields yields a row with `value == previous_value`) | Comet storage, verified Keccak preimage `(account, user_basic_slot)` |
| `GlobalState` `COMET_BASE_SUPPLY_INDEX` / `COMET_BASE_BORROW_INDEX` | bits 0..64 and 64..128 of the indices word, one row each per written word | Comet storage, `indices_slot` |
| `GlobalState` `COMET_TOTAL_SUPPLY_BASE` / `COMET_TOTAL_BORROW_BASE` / `COMET_LAST_ACCRUAL_TIME` / `COMET_PAUSE_FLAGS` | bits 0..104, 104..208, 208..248 and 248..256 of the totals word, one row each per written word | Comet storage, `totals_slot` |
| `GlobalState` kinks, rate slopes, rate bases, scales | `QUALIFIED_CONSTANT` / `DECLARATION` rows of the bound implementation's immutables | parameters, cross-checked against the pinned constants |
| `ModelEpoch` INVALIDATED | every persisted write to the implementation pointer, including an equal-value write and each step of an in-block excursion (`IMPLEMENTATION_POINTER_WRITE`); code change on the Comet or its implementation (`CODE_CHANGE`); each with evidence; decoding ends at the earliest invalidation ordinal | persisted writes and code changes |
| `ModelEpoch` + `Dependency` | binding rows at the activation block and on the heartbeat (initial entry: `basis_carryover = true`, `global_carryover = false`; every configured successor resets both) | parameters |
| `BlockClock` | exactly one per block | header |

One persisted write to a packed word yields one row per decoded field, as the
contract requires; consumers that want change-only semantics compare `value`
with `previous_value`. Tracking indices (bits 128..256 of the indices word) and
the non-principal fields of the user word (bits 104..256: `baseTrackingIndex`,
`baseTrackingAccrued`, `assetsIn`, `_reserved`) are reward and collateral
bookkeeping and are not decoded.

`balanceOf(account)` is `principal > 0 ? principal * accruedSupplyIndex / 1e15 : 0`
and `borrowBalanceOf` is `principal < 0 ? -principal * accruedBorrowIndex / 1e15 : 0`
(the negation of int104 min reverts), where the accrued index projects the
stored index to the evaluation timestamp with the per-second rate derived
from utilization and the implementation's immutable kink / slope / base
constants. Comet rates are immutables of the implementation, so every
governance rate change deploys a new implementation and starts a new epoch.
An idle block changes the evaluated balance of every account without any
row; an account without a row is unknown, not zero.

## Parameters

The default manifest parameters bind no market and emit only `BlockClock`.
[`tests/fixtures/mainnet-cusdcv3-epoch.json`](tests/fixtures/mainnet-cusdcv3-epoch.json)
is the Ethereum cUSDCv3 configuration the synthetic tests use: Comet
`0xc3d688B6…cdc3`, USDC base, immutables from the pinned
`deployments/mainnet/usdc/configuration.json` rate parameters scaled to
per-second factors, storage slots `0` (indices), `1` (totals) and `5`
(`userBasic`) with the other mappings `2, 3, 4, 6, 7`, and the reviewed
unstructured slot `comet.reentrancy.guard` (`CometCore.sol:60`,
`keccak256` of the label = `0xc98c7730…53ac`, written `0→1→0` by every
guarded call: `supply`, `withdraw`, `transfer`, `buyCollateral`, `absorb`).
`producer_versions` must be a subset of `[4, 5]`; `base_index_scale`,
`factor_scale` and `base_scale` must equal the pinned `1e15`, `1e18` and
`10^base_decimals`.

The slot numbers and bit ranges are **compiler-verified**: `solc 0.8.15
--storage-layout` of the pinned source is committed under
[`docs/evidence/storage-layouts/comet@f766f515.json`](../../docs/evidence/storage-layouts/comet@f766f515.json)
and [`tests/storage_layout.rs`](tests/storage_layout.rs) pins every fixture slot
and bit range to it and checks that no compiled slot is left unreviewed
([provenance](../../docs/storage-layout-provenance.md)). The synthetic fixture uses placeholder
`implementation` and `activation_block` values. The
[Ethereum replay](#ethereum-replay) applies the observed implementation and
the rate constants returned by its getters at the sampled heights.

`activation_ordinal` (optional, default `0`) is the first execution ordinal of
`activation_block` at which the epoch applies. Effects earlier in that block,
such as the upgrade write that installs this epoch's implementation, belong to
the previous epoch: they are neither decoded under this epoch nor treated as
invalidating it. The BOUND row carries the activation ordinal as its `ordinal`,
so a consumer applying rows in ordinal order sees the previous epoch's
invalidation before this epoch's binding.

Version 0.2.0 / spec revision 4 supports immutable reset-only successor
schedules for each Comet market. IDs and activation positions must increase
strictly per market after sorting by activation; entries may be unordered and
IDs may skip numbers. Effects belong to `[activation, next activation)`.
Pointer/code changes at the exact successor start invalidate that successor;
qualified activation after an installing write must be supplied explicitly.

The physical storage stream is validated before splitting epochs. The owning
epoch selects signed-principal/packed-word decoding, and retired predecessor
holder/global prefixes are omitted from END_OF_BLOCK output. Every configured
successor resets holder and global state, regardless of matching layout or
principal type. BOUND and later heartbeats redeclare only their own rate
immutables/dependencies; missing successor inputs stay unknown until fresh
observations or an independently qualified checkpoint. Initial-entry flags and
single-epoch rows stay compatible apart from the new versioned clock.

Supply the complete schedule from stream start. Appending a successor changes
the raw parameter hash and requires a newly qualified stream/checkpoint rather
than continuing an existing ledger. These offline transitions do not establish
deployed runtime/activation, a new WASM/SPKG or live getter/holder qualification.

Every persisted write to a storage-pointer slot invalidates the epoch with its
own evidence row, including a write back to the same value and each step of an
excursion that restores the pointer within the block, as the
`BINDING_KIND_STORAGE_POINTER` contract in `proto/v1/balance_state.proto`
requires. Reducing an excursion X→Z→X to its end points would otherwise hide a
temporary implementation that ran inside the block.

Spec revision 3 introduced decoding only the half-open interval from activation
(inclusive) to the earliest persisted invalidation (exclusive). Unknown writes
before that cutoff still fail; writes at or after it are not decoded under
the old model. Raw ordering and continuity checks still cover all owned
storage writes. Every invalidation keeps its original evidence, including
restored and equal-value guarded writes. Failed transactions and reverted
frames cannot supply a cutoff.

An invalidated market emits no holder basis or observed/derived end-of-block
globals in that block: even a valid prefix cannot describe end-of-block
state. Unaffected markets keep their rows; qualified declarations remain
historical binding evidence. Counts match the emitted rows. A consumer keeps
the market suspended, and a newer BOUND must discard retained basis after
suspension even with compatible storage (`basis_carryover = true`); fresh
observations or a verified checkpoint are required. See the
[contract](../../docs/balance-state-contract.md) and the synthetic
[projector-to-consumer tests](https://github.com/pinax-network/substreams-evm-balances/blob/6dade8957887c0c278cfa8da6bef61b9cc22f534/common/retention/tests/projector_invalidation.rs).

## Fail-closed rules

| Condition | Result |
| --- | --- |
| Non-Extended block, `Block.ver` not listed, incomplete transaction data, malformed identity or timestamp | block fails |
| Persisted Comet write that is not the indices word, the totals word, the pointer, a `userBasic` entry or a reviewed slot / mapping (`other_slots`, `other_slot_names`, `other_mapping_slots`, chained through verified preimages) | `unresolved storage for Comet 0x… at key 0x…` |
| Two writes to one key with equal ordinals, or a write whose old value is not the previous new value | `ambiguous` / `discontinuous`, naming the contract, key and ordinals |
| Overlapping slots (including a named slot equal to a configured one), non-decimal or inconsistent constants, `base_decimals > 18`, unknown parameter fields, producer versions outside 4 and 5, duplicate markets | parameters rejected |

Reverted frames and failed transactions never contribute, per the shared
[`common/persist`](../../common/persist) rules; ordinary no-op balance writes are suppressed while guarded pointer noops invalidate.

## Validation

```sh
cargo test --locked -p compound-v3-balance-state
cargo clippy --locked -p compound-v3-balance-state --all-targets -- -D warnings
cargo check --locked -p compound-v3-balance-state --target wasm32-unknown-unknown
make -C compound-v3/balance-state pack
```

Synthetic tests cover signed principal limits and sign changes, tracking-only
writes, delegate calls, implementation changes, reverts, broken ordering,
successor epochs and incomplete inputs. The historical
[conformance model](https://github.com/pinax-network/substreams-evm-balances/blob/6dade8957887c0c278cfa8da6bef61b9cc22f534/conformance/src/comet.rs)
documents accrual and integer rounding.

## Ethereum replay

On 2026-12-15, four independent windows of Ethereum Extended v5 blocks
were replayed for USDC Comet `0xc3d688b66703497daa19211eedff47f25384cdc3`.
The proxy pointed to `0x0b07565a8ef48170e15918b251ebd95109b23255`
at all twelve sampled heights. Both kink getters returned 90%. Using the
synthetic 80% fixture here would give incorrect rates. The
[archive observations](tests/fixtures/mainnet-replay.json) record the exact
getter values, runtime digests and source block hashes. Each window starts
with the parent and ends one idle block after the observed transaction.

| Window (inclusive) | Transaction | Metric | Closing amount | Amount 12 seconds later |
| --- | --- | --- | ---: | ---: |
| 26,616,011–26,616,013 | 141 in 26,616,012 | Debt | 3,451,967,973 | 3,451,968,014 |
| 26,616,098–26,616,100 | 153 in 26,616,099 | Supply | 25,903,214,541,276 | 25,903,214,755,352 |
| 26,616,818–26,616,820 | 47 in 26,616,819 | Supply | 6,776,629,845,303 | 6,776,629,901,317 |
| 26,617,025–26,617,027 | 157 in 26,617,026 | Supply | 264,650,018 | 264,650,020 |

Amounts are USDC base units for the nonzero position in each window.
Transaction 141 changed the borrower's signed principal from −2,421,680,689
to −2,694,922,788. Supply stayed zero at all three clocks. Transaction 47
also affected a fifth holder who returned to zero after two writes.
All 15 holder/block observations agreed with both archive getters.

The [Rust regressions](tests/captures.rs) retain each active transaction and
its original block header. The slices matched the complete blocks' output.
The tests verify both ends of the six decoded global fields and every
principal write, including the round trip to zero. They reconstruct the
supply and borrow indices at the transaction time and check supply and
debt using each clock. The idle block needs no synthetic holder row.
For a daily value, carry the principal and market inputs forward within the
same epoch and recompute the indices at the last block of the day.

Each test starts a fresh binding at its active block. These samples do not
establish historical activation, continuity across gaps, producer or tracer
versions, or complete holder coverage. No other holders were initialized.
