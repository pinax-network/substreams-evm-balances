# compound-v2/balance-state

A single RPC-free `map_events` reads Firehose Extended blocks and emits
**`evm.balance_state.v1.Events`** ([contract](../../docs/balance-state-contract.md))
for explicitly qualified Compound v2 cToken epochs. It does not emit
`evm.balances.v1`. Three metrics stay distinct and the map carries inputs for
all of them without computing any:

| Metric | What it is | Rows |
| --- | --- | --- |
| cToken `balanceOf` | the stored share count | `HolderBasis` SHARES |
| `exchangeRateStored` conversion | `(cash + totalBorrows - totalReserves) * 1e18 / totalSupply`, or `initialExchangeRateMantissa` when supply is zero | `GlobalState` market words + cash |
| `balanceOfUnderlying` | shares times the exchange rate **after** `accrueInterest`, which needs the rate model, the accrual block and the block clock | the above + rate-model rows |

The consumer evaluates with the formulas of the former [`conformance::compound_v2`](https://github.com/pinax-network/substreams-evm-balances/blob/6dade8957887c0c278cfa8da6bef61b9cc22f534/conformance/src/compound_v2.rs)
(removed with the host tools on 2026-10-03) at a canonical block clock: `accrue_with` reproduces the block-delta,
borrow-rate, truncation and ordering of the bound cToken revision
(`CTokenRevision::Legacy2019` for the 2019 cUSDC/cETH: borrow-rate cap 5e14
checked before the block delta; `Current` for the 0.8.10 tree: cap 5e12) and
rate model (`RateModel::Jump`, `RateModel::WhitePaper2019`), and
`underlying_balance_with` the truncated conversion. The map never replaces
the ERC-20 share amount with an underlying-equivalent value.

## What is emitted

| Table | Row | Source |
| --- | --- | --- |
| `HolderBasis` (`SHARES`) | `accountTokens[holder]` before the first and after the last write of the block | cToken storage, verified Keccak preimage `(holder, account_tokens)` |
| `GlobalState` `COMPOUND_V2_TOTAL_BORROWS` / `TOTAL_RESERVES` / `TOTAL_SUPPLY` / `BORROW_INDEX` / `ACCRUAL_BLOCK_NUMBER` / `RESERVE_FACTOR_MANTISSA` / `INITIAL_EXCHANGE_RATE_MANTISSA` | the cToken scalar words, scales `1` or `1e18` | cToken storage, configured slots |
| `GlobalState` `COMPOUND_V2_TOTAL_CASH` (`key` = cToken) | CErc20: the low `value_bits` of `underlying.balances[cToken]` from the qualified underlying's mapping (USDC: 255 bits, the blacklist flag lives in bit 255); CEther: persisted native balance changes of the cToken, with no `storage_slot` (a native balance has none) | underlying storage or cToken balance changes |
| `GlobalState` `COMPOUND_V2_IRM_*` | rate-model storage writes for configured slots (jump models' `updateJumpRateModel`), and qualified constants at BOUND / REAFFIRMED at the activation ordinal: `blocksPerYear`, and the 2019 WhitePaper model's per-year `IRM_BASE_RATE_PER_YEAR` / `IRM_MULTIPLIER_PER_YEAR` (set only by its constructor) | rate-model storage, parameters |
| `ModelEpoch` INVALIDATED | every persisted write, including equal-value and restored ones, to the rate-model pointer on the cToken (`RATE_MODEL_CHANGE`), the delegator implementation pointer, the cToken's `underlying` word or the underlying implementation pointer, each with its own evidence; code change on the cToken, its implementation, the rate model, the underlying or its implementation; each with evidence word or code hash. The first such row ends the epoch at its ordinal: effects at that ordinal or later in that block are not decoded, so an upgrade's `_becomeImplementation` writes yield the evidence instead of failing the block | persisted writes and code changes |
| `ModelEpoch` + `Dependency` | binding rows at activation and on the active epoch's heartbeat. The first configured entry preserves `basis_carryover = true`, `global_carryover = false`; every successor resets both flags. Dependencies name implementation (delegators), interest-rate model and underlying as storage pointers on the cToken, and the underlying's implementation as a depth-2 pointer. `balance_asset` / `balance_decimals` name the underlying (empty for native ether) and `basis_scale` the 1e18 exchange-rate mantissa | parameters |
| `BlockClock` | exactly one per block | header |

Cash is cross-contract state. A direct USDC transfer to cUSDC or an ETH
transfer to cETH changes the exchange rate without any cToken write; the map
records those as `TOTAL_CASH` rows on the block they persist. CErc20 cash is
read only when the parameters bind the underlying's balances-mapping model
with its own `model_id` and `source_pin`; an underlying whose `balanceOf` is
not a plain mapping read (rebasing, fee-on-transfer, cDAI's DSR pot) must not
be configured this way. Rate-model reads are inputs for the consumer's
`accrue`; a change of the rate-model address is an epoch invalidation, not a
silent parameter switch.

## Parameters

The default manifest parameters bind no market and emit only `BlockClock`.
[`tests/fixtures/mainnet-ctoken-epochs.json`](tests/fixtures/mainnet-ctoken-epochs.json)
is the synthetic layout fixture. It binds cUSDC (`CErc20`, USDC cash via the FiatToken `balances` mapping,
`IRM_USDC_Updateable` LegacyJumpRateModelV2 slots) and cETH (`CEther`, native
cash, `Base0bps_Slope2000bps` 2019 WhitePaper per-year constants).

**The deployed cUSDC and cETH do not run the current compound-protocol tree.**
Their ABI in the pinned `networks/mainnet-abi.json` (`decimals` as `uint256`,
a public `initialExchangeRateMantissa`, a three-field `AccrueInterest`, a
constructor without `admin_`) is the 2019 source, whose `ReentrancyGuard`
puts `_guardCounter` in slot 0 and shifts every word from `admin` up by one.
The fixture follows that layout (`_guardCounter` 0, name 1, symbol 2,
`decimals` 3, admin 4, pendingAdmin 5, comptroller 6, `interestRateModel` 7 …
`totalSupply` 14, `accountTokens` 15, allowances 16, borrow snapshots 17,
`underlying` 18). The 2019 guard counter increments on every `nonReentrant`
call and is reviewed storage. cUSDC's `LegacyJumpRateModelV2` (2020) keeps
`BaseJumpRateModelV2`'s storage (multiplier 1, base 2, jump 3, kink 4) and
arithmetic. The historical cETH fixture's 2019 `WhitePaperInterestRateModel` stores per-year
`multiplier` (0) and `baseRate` (1) and divides the annual rate per call.
These slots are **compiler-verified**:
[`compound-protocol-2019@f385d719.json`](../../docs/evidence/storage-layouts/compound-protocol-2019@f385d719.json)
(the initial public tree, solc 0.5.17 standard-JSON storage layout),
[`compound-protocol-legacy-jump@4caf72a1.json`](../../docs/evidence/storage-layouts/compound-protocol-legacy-jump@4caf72a1.json),
and for current-tree delegators such as cDAI
[`compound-v2@a3214f67.json`](../../docs/evidence/storage-layouts/compound-v2@a3214f67.json)
(solc 0.8.10), all pinned by [`tests/storage_layout.rs`](tests/storage_layout.rs)
with completeness checks. The synthetic fixture's USDC implementation and
activation heights are placeholders. Slot 9 of FiatTokenV2_2 at
circlefin/stablecoin-evm v2.2.0 holds `balanceAndBlacklistStates`. Bit
255 is the blacklist flag, so the cash binding uses `value_bits: 255`.

The [Ethereum replay](#ethereum-replay) applies the observed USDC pointer
and the deployed cETH jump model. The map accepts `blocks_per_year` of
`2628000` only for this binding. The other reviewed bindings use `2102400`.

| Required cETH parameter | Value |
| --- | --- |
| Chain, kind and market | `1`, `cether`, `0x4ddc2d193948926d02f9b1fe9e1daa0718270ed5` |
| cToken decimals, underlying decimals and interest rate model pointer slot | 8, 18 and 7 |
| Rate model address | `0xf9583618169920c544ec89795a346f487cb5a227` |
| Model ID | `compound-v2/legacy-jump-rate-model-v2-2628000` |
| Source pin | `sha256:de5c21babdd065cd0988b76bae5607f5d86d8183d35d64eaf89dda18a4357e9e` |
| Slots 1 through 4 in order | `multiplier_per_block`, `base_rate_per_block`, `jump_multiplier_per_block`, `kink` |
| Only constant | `blocks_per_year` = `"2628000"` |

The caller must independently verify these bindings before activation. The
map validates the configuration and watches for later changes. It cannot
query the implementation or determine which model a market already uses.

Spec revision 4 accepts a complete schedule of reset-only epochs per market.
Entries may be supplied in any order; IDs must be positive and strictly increase
in activation order, with unique activation positions. IDs may have gaps.
Appending a successor changes the raw parameter digest: configure the complete
schedule from stream start, or qualify a new stream/checkpoint. Existing ledger
state cannot silently move to a different parameter digest.

`activation_ordinal` (optional, default `0`) is the first execution ordinal of
`activation_block` at which the epoch applies. Effects earlier in that block,
such as the upgrade write that installs this epoch's implementation, belong to
the previous epoch: they are neither decoded under this epoch nor treated as
invalidating it. The BOUND row carries the activation ordinal as its `ordinal`,
so a consumer applying rows in ordinal order sees the previous epoch's
invalidation before this epoch's binding. The next configured activation is
exclusive: a pointer or code change exactly at that position belongs to the
successor and invalidates it. Each market/epoch selects its own layout, rate
model, underlying cash binding and native-balance effects. Physical storage and
native-cash ordering/continuity are checked across all owned effects before
splitting by epoch or applying invalidation cutoffs. Shared dependencies are
checked once physically and interpreted for every owning market.

Every persisted write to a storage-pointer slot invalidates the epoch with its
own evidence row, including a write back to the same value and each step of an
excursion that restores the pointer within the block, as the
`BINDING_KIND_STORAGE_POINTER` contract in `proto/v1/balance_state.proto`
requires. Reducing an excursion X→Z→X to its end points would otherwise hide a
temporary implementation that ran inside the block.

Since spec revision 3, extraction decodes only the half-open interval from activation
(inclusive) to the earliest persisted invalidation (exclusive). Unknown writes
before that cutoff still fail; writes at or after it are not decoded under
the old model. Raw ordering and continuity checks still cover all owned
storage writes. Every invalidation keeps its original evidence, including
restored and equal-value guarded writes. Failed transactions and reverted
frames cannot supply a cutoff.

An invalidated or scheduled-retired epoch emits no holder basis or
observed/derived end-of-block globals in that block: even a valid prefix cannot describe end-of-block
state. Unaffected markets keep their rows; qualified declarations remain
historical binding evidence. Every in-block activation still emits BOUND and
fresh constants/dependencies. A predecessor may emit its ordinal-zero heartbeat
before a later in-block activation; retired entries emit nothing on subsequent
blocks. Counts match the emitted rows. Every configured successor sets both
carryover flags false, including later heartbeats: old holder/cash/accrual/IRM
facts cannot carry into it, even when the layout is unchanged. Fresh suffix
observations or a qualified exact checkpoint must initialize the new model;
unobserved values remain unknown on quiet blocks. A consumer also keeps an
invalidated model suspended until a valid newer BOUND. See the
[contract](../../docs/balance-state-contract.md) and the synthetic
[projector-to-consumer tests](https://github.com/pinax-network/substreams-evm-balances/blob/6dade8957887c0c278cfa8da6bef61b9cc22f534/common/retention/tests/projector_invalidation.rs).

## Fail-closed rules

| Condition | Result |
| --- | --- |
| Non-Extended block, `Block.ver` not listed (only 4 and 5 may be listed), incomplete transaction data | block fails |
| Persisted cToken write that is not a configured scalar, `accountTokens` entry, pointer or reviewed slot / mapping member (struct words and nested mappings through verified preimages) | `unresolved storage … refusing incomplete balance state` |
| Two changes to one key with equal ordinals, or a change whose old value is not the previous new value | `ambiguous` / `discontinuous`, naming the contract, key and ordinals |
| Cash kind not matching the market kind, unqualified underlying model, ERC-20 cash without `slots.underlying`, an underlying implementation slot without its address, overlapping slots, a rate-model parameter bound both as slot and constant, a malformed decimal constant, an unreviewed annualization factor or a partial cETH jump binding, producer versions outside 4 and 5, unknown fields | parameters rejected |

Reverted frames and failed transactions never contribute, per the shared
[`common/persist`](../../common/persist) rules.

## Validation

```sh
cargo test --locked -p compound-v2-balance-state
cargo clippy --locked -p compound-v2-balance-state --all-targets -- -D warnings
cargo check --locked -p compound-v2-balance-state --target wasm32-unknown-unknown
make -C compound-v2/balance-state pack
```

Synthetic tests cover invalidation, layout and clock guards, donated cash,
rate changes, repeated writes and successor epochs. The historical
[conformance model](https://github.com/pinax-network/substreams-evm-balances/blob/6dade8957887c0c278cfa8da6bef61b9cc22f534/conformance/src/compound_v2.rs)
documents the arithmetic, including truncation at each division.

## Ethereum replay

On 2026-12-15, the two three-block windows below were replayed from complete
Ethereum Extended v5 captures. Each window covers the parent, a transaction
affecting the market and the next idle block. The
[archive observations](tests/fixtures/mainnet-replay.json) include canonical
block IDs, payload digests, code digests and the nine holder/block observations
for three holders. [Rust regressions](tests/captures.rs) use the full cUSDC
block and the cETH transaction slice, which retains the original header and
transaction bytes. Removing the other transactions preserved every output row.

| Window (inclusive) | Market | Activity and closing shares in base units |
| --- | --- | --- |
| 26,612,387–26,612,389 | cETH | Transaction 111 in 26,612,388 redeemed all 251,899,128 shares. Native cash decreased by 50,645,859,717,239,803 wei. |
| 26,616,602–26,616,604 | cUSDC | Transaction 1 in 26,616,603 left 33,529,519,303,717 shares with the borrower. The liquidator received and redeemed 28,143,800,398,770 shares, closing at zero. |

Both markets matched all six observed state changes and both ends of each
holder write against the archive. The reserve factor was 100% for both
markets. Interest and the increase in reserves therefore cancel when
computing the exchange rate. The tests check the accrued borrow index and
total borrows independently, as well as the stored and projected rates and
each holder's `balanceOfUnderlying`.

The historical WhitePaper configuration would misidentify cETH in this
sample. Both observed rate models are LegacyJumpRateModelV2 deployments,
with different annualization constants. See the compiled runtime evidence
for [cETH](../../docs/evidence/storage-layouts/compound-legacy-jump-ceth@f9583618.json)
and [cUSDC](../../docs/evidence/storage-layouts/compound-legacy-jump-cusdc@d8ec5601.json).
The USDC proxy pointed to `0x43506849d7c04f9138d1a2050bbf3a0c054402dd`
at the three cUSDC heights.

The first height of each window is a test boundary. Production use still
requires independent checks of historical activation, producer and tracer
versions, runtime continuity and starting state. No other holders were
initialized or checked.
