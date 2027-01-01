# erc20/balances: evm-balances-erc20

An RPC-free `map_events(block)` reads Firehose Extended blocks and emits
**`evm.balances.v1.Events`**, and `db_out` writes them into the substreams-evm
ClickHouse tables (`erc20_balances`, `blocks` and the ERC-20 history), whose
schema the spkg embeds. The package is `evm_balances_erc20`: release tag and
spkg `evm-balances-erc20-v<version>`, BSC database
`bsc:evm-balances-erc20@<version>` ([ClickHouse](../../docs/clickhouse.md)).
Native balances are the separate [`native/balances`](../../native/balances/README.md)
package with their own database.

`map_events` uses the exact shared protobuf and Rust types from
[`erc20/balances` in the original repository](https://github.com/pinax-network/substreams-evm/tree/9f723e4b28a3abad755384ff1329950ea1287938/erc20/balances)
and [`proto/v1/balances.proto`](../../proto/v1/balances.proto).
It takes no params, uses no stores and adds no protobufs; its only cache is
the `map_events` output, and `db_out` takes no params either. Balances are
inferred per block for every contract from its `Transfer` flows and persisted
storage. There are no layout parameters, token lists or RPC calls.

This module requires Firehose Extended blocks. It lives in
`substreams-evm-balances` (formerly `substreams-evm-extended`) so Extended-only
processing stays separate from the original repository. Until v0.6.1 the
combined `evm-balances` package imported this manifest and wrote its rows; since
v0.7.0 this package's own `db_out` writes them into its own database, so an
ERC-20 change never resyncs native balances
([why](../../docs/clickhouse.md)). The earlier CLI native-sink path and its
smoke evidence are at
[`cb62110`](https://github.com/pinax-network/substreams-evm-balances/tree/cb6211007f1f9d0cb5852a6b666da475a8fa6542/erc20/balances/clickhouse).
[Migration provenance](../../docs/migration.md) distinguishes
the preserved historical package from the package built in this repository.

## Rules

A block fails only when it is not a complete Extended block (detail level,
producer version 3–5, block identity, transaction status and calls; since
v0.7.9 an OP-stack deposit recorded without a status, calls, receipt or gas is
accepted, because it ran no code) or when the
embedded [persistence rules](src/persist.rs) cannot resolve it. Since v0.7.4 a
block they refuse is retried once, with each failed SetCode transaction's
self-authorization that cannot apply marked discarded
([producer releases](#producer-releases)); any other refusal stands. Inference
itself never fails a block: any doubt drops that contract's rows for the block. Work
per block is bounded by the block's calls, logs, writes and 64-byte preimages;
longer recorded preimages are never decoded. Per block and per contract
([`src/infer.rs`](src/infer.rs)):

1. **Candidates** are the RPC reference's `(contract, holder)` pairs: logs of
   non-reverted calls in successful transactions matching its 64 event shapes,
   their participants, `tx.from` and the emitting contract. Since v0.7.4
   (owner, 2026-10-17), Tether `Issue`/`Redeem`, whose holder the reference
   took from an `owner()` call, name the msg.sender of the emitting frame
   (both are owner-only and move the sender's balance), and TrueCurrency's
   `DestroyedBlackFunds(address indexed, uint256)`, which the reference lacks,
   names its holder.
2. **Votes**: in every such call frame, each holder's signed net `Transfer` flow
   is compared with the net persisted delta of the frame's writes whose key has
   a verified same-frame preimage of the holder's key under a mapping base:
   Solidity's `pad(holder) || slot` or, since v0.7.4 (owner, 2026-10-17),
   Vyper's `slot || pad(holder)` with a slot below 2^64. Vyper's `HashMap`
   uses that order in every release from 0.1 to 0.5, so crvUSD, CRV, Curve
   pools and gauges and Yearn vaults are inferred. Since v0.7.6 (owner,
   2026-11-05) Solady's ERC-20 order, `keccak(holder || 0^8 || seed)` with
   the balance seed `0x87a211a2`, a 32-byte preimage, is a third: pUSD on
   Polygon (8.3 M transfers a day) and AERO on Base are Solady tokens that
   v0.7.5 never inferred. The orders are
   different bases and never share votes or reads. DELEGATECALL frames match
   by the proxy address of logs and writes. Exact votes for flows below
   10^6 do not count for a mapping that also mismatches. `Deposit`,
   `Withdrawal`, `Mint` and `Burn` do not vote, because staking pools and lock
   ledgers emit the same shapes, so a contract without a nonzero `Transfer` in
   the block is not inferred, with exceptions since v0.7.4 (owner,
   2026-10-17). In such a block, a CALL frame to the contract, neither failed
   nor reverted, whose only log of the contract states an amount that the
   frame's own execution backs votes that amount:
   - a WETH9 deposit: `Deposit(holder, wad)` in a frame called by the holder,
     whose input is empty (the fallback) or starts with `deposit()`, that
     receives exactly wad in native value, makes no call and writes one word
     of the contract;
   - a WETH9 withdrawal: `Withdrawal(holder, wad)` in a frame called by the
     holder, whose input starts with `withdraw(wad)`, that receives no value,
     whose only call pays exactly wad to the holder (a CALL with no input and
     the 2,300 gas of a Solidity `transfer`, neither failed nor reverted) and
     that writes one word of the contract;
   - a TetherToken `destroyBlackFunds(holder)`: the 1-topic
     `DestroyedBlackFunds(holder, amount)` in a frame that makes no call,
     whose input names the holder and whose writes are the holder's word,
     which ends at zero, and one unhashed word (the supply), which falls by the
     amount;
   - since v0.7.6 (owner, 2026-11-05), a DSToken `burn(guy, wad)`,
     `burn(wad)`, `mint(guy, wad)` or `mint(wad)` (MKR): the 2-topic
     `Burn(guy, wad)` or `Mint(guy, wad)` in a frame whose input names guy
     and wad (`burn(wad)`/`mint(wad)` from guy itself), whose only calls are
     DSAuth's `canCall` lookups of its authority (no value), and whose writes
     are guy's word, moving by wad, the supply, an unhashed word moving the
     same way, and for a burn by another caller at most the allowance
     `allowance[guy][caller]`. MKR's conversion to SKY burns MKR this way
     without a `Transfer`, which left 4,407 MKR holders stale.

   The holder's word must have the frame's preimage `pad(holder) || base`.
   Wallets append bytes to WETH9 call data, so its inputs are matched by
   prefix. On the 2,238 live WETH and WBNB frames of 124 Ethereum and BSC
   blocks this rejects one genuine deposit, a fallback with 68 bytes of call
   data; of 27 frames of 24 other contracts with these events, only a WBNB
   copy's passes. No state crosses blocks: a contract whose `Transfer`s vote
   one mapping and which also keeps a WETH9-shaped native ledger would get the
   ledger's word in a block without a `Transfer`; none was seen. Tether
   `Issue`/`Redeem` never vote: a deprecated TetherToken still issues to its
   owner once its `balanceOf` forwards to the upgraded contract.
3. **Base**: the mapping every keyed `balanceOf` reads, if it has exact votes;
   otherwise the mapping with the most exact votes. A tie never elects a
   mapping. One [dividend mint](#single-holder-proofs-since-v078) can still
   prove the holder's closing amount.
   A traced `balanceOf` is keyed when its storage context recorded the
   preimage of the holder's key under a base; see
   [producer releases](#producer-releases).
   Inner mappings (with their own 64-byte preimage, such as allowances) and
   mappings with more large mismatches than exact votes (a packed word whose
   other field moves) are never chosen. Since v0.7.5 (owner, 2026-11-04) a
   large mismatch whose delta is also rescaled (rule 4) counts only against
   its holder, which gets no row: USDG keeps some accounts' balance in the low
   64 bits of a word with a timestamp and an accumulator above it, and two
   such accounts outvoted one exact vote.
4. **Exclusions**: malformed records or event addresses; removed code or a
   self-destruct; discontinuous writes to a key; a traced `balanceOf(holder)`
   that calls another contract (a beacon `implementation()` lookup followed by
   its DELEGATECALL is allowed) or contradicts the stored word at its execution
   ordinal, or a keyed one that reads another holder mapping; a successful
   `balanceOf` call to the contract that keeps only its 4-byte selector or has
   no return data, the shape a producer leaves when it cuts a call, where a
   cut was possible ([producer releases](#producer-releases)). Since v0.7.5
   (owner, 2026-11-04) a read that returns the stored word with its bits from
   some k >= 64 up cleared, the low field of a packed word, leaves only its
   holder without a row: AaveTokenV3 (AAVE) keeps a holder's delegation mode
   in the word's top byte and delegated power above its 104-bit balance, and
   its `balanceOf` returns the balance. A `balanceOf`
   input of more than 36 bytes is read as `balanceOf(input[16..36])`, as the
   ABI decoder reads it; a shorter one, or a longer one with nonzero upper
   address bytes, only vetoes. Since v0.7.4, a candidate's written word under
   the base whose next or second next key is also written in the block is a
   struct field, such as Curve BoostV2's `Point` (bias, slope, ts), which
   need not be the balance: it excludes the contract unless the holder's own
   keyed `balanceOf` traced after its last write shows the word. Of the
   48,106 rows v0.7.4 gives on the 131 saved blocks, one is such a word, and
   that read shows it: a holder of an ERC-4626 vault of USDT at Ethereum block
   23,892,123, which keeps the holder's index snapshot next to its shares.
   Since v0.7.4 a traced `scaledBalanceOf(holder)` (`0x1da24f3e`: a completed
   CALL or STATICCALL with at least 36 bytes of input, a padded address
   argument and a 32-byte return) excludes the contract when it reads the
   chosen mapping: keyed to exactly the holder's key under the base with no
   call out, or, in a non-reverted frame, returning the holder's stored word
   at its ordinal. The word is then a scaled balance that `balanceOf`
   converts, such as the shares of Liquorice's lending-pool tokens
   ([computed balances](#limits)). Scaled reads never choose the base or
   supply the output value. Since v0.7.8 they also corroborate a
   [complete supply exit](#single-holder-proofs-since-v078). On the 131
   saved blocks this removes exactly two rows, the share words of Liquorice's
   LLCUSDC and LDWETH at Ethereum block 25,852,210, which v0.7.3 emitted at
   about 1000 times the RPC era's `balanceOf`. Since v0.7.4 a holder whose net
   delta under the chosen base is nonzero and differs from its flow by a
   factor of at least 1000 (`|delta| >= 1000 |flow|` or
   `1000 |delta| <= |flow|`) also excluded the contract; since v0.7.5 (owner,
   2026-11-04) only that holder gets no row, and the exact votes keep the
   others'. The word is in
   another unit for that holder, as Origin's OUSD and OETH keep a rebasing
   holder's credits (about 6.1e8 and 8.5e8 per token), while the exact votes
   come from non-rebasing accounts, whose credits are their balance. It
   removes no row on the 131 saved blocks (an offline model of the rules puts
   every mismatch under a chosen base there within 0.42 to 1.18 times the
   flow). On Ethereum blocks 26,197,322 (OUSD) and 26,197,859 (OETH) it
   removes 7 rows: the two rebasing holders' credits, which v0.7.3 emitted at
   6.09e8 and 8.54e8 times the RPC era's value, and the rows of the tokens'
   non-rebasing holders, 4 of which equal the RPC era at the block (the fifth
   has no RPC-era bar there). v0.7.5 gives those five rows back, each equal to
   `balanceOf` at the block.
5. **Other holder state**: when other mappings mismatch the event flows at least
   as often as the base matches them, as reward and reflection tokens do, only
   holders with their own keyed `balanceOf` keep rows. With two or more exact
   votes, or since v0.7.6 (owner, 2026-11-05) one whose flow is not dust, and
   no other exactly matching mapping, mismatches below a thousandth of the
   flow (counters) are ignored: HEX's `stakeStart` burns with a `Transfer`
   and bumps the holder's stake-list length in the same frame, which v0.7.5
   took as a second holder mapping when it was the token's only vote. Since
   v0.7.6 a mismatch of at least a thousand times the flow that is no whole
   multiple of it never counts: a packed struct beside the balance, such as
   sUSDe's cooldown (an end time and an amount of USDe), which left 17,173
   of sUSDe's 69,226 rows stale. A reflection token's `rOwned` moves by the
   flow times the rate, a whole multiple, and still counts.
6. **Rows**: candidate holders written under the base get their last persisted
   word. If that write's frame has no `Transfer`/`Deposit`/`Withdrawal`/`Mint`/`Burn`
   naming a holder other than the contract itself (an admin, a sync or a flag
   write), that holder needs its own keyed `balanceOf`, traced after that
   write: a read before it saw only the earlier word. FiatToken v2.2's
   blacklist flag, which its `balanceOf` masks, is never vouched this way:
   since v0.7.4 a read that returns the flagged word without the flag does
   not drop the token ([FiatToken blacklists](#limits)). Since v0.7.5 (owner,
   2026-11-04) a holder whose writes after an explained one in the block only
   toggle that flag, each in a frame whose `Blacklisted` or `UnBlacklisted`
   names it, gets the explained word, which `balanceOf` returns; such a read
   is checked against the word stored where it runs, not against a later
   one. Since v0.7.4 a Tether `Issue`/`Redeem`
   (for the frame's sender) or `DestroyedBlackFunds` in the frame also
   explains the write when its amount equals the frame's net change of the
   holder's word, a destruction also leaving it at zero. The contract's own
   word needs no explanation, except under a Vyper base since v0.7.4 (owner,
   2026-10-17): there the contract's own row is never emitted, from a write
   or a read, because a Yearn v3 vault's `balanceOf(self)` is its word less
   the shares still unlocking, which fall with time and no write. A
   candidate without a write gets the value of a keyed `balanceOf` that read
   only the base. Everyone else stays unknown; nothing becomes zero.

Writes chain, and reads compare with the stored word, in execution order: by
ordinal, except in a recognized Polygon state-sync transaction, which is
ordered by depth-1 call, then ordinal ([Polygon state syncs](#limits)).

### Paired transfers since v0.7.7

The normal path still requires a winning mapping and drops ambiguous reads.
Three narrower cases use the same block, candidate, persistence and truncation
checks. None carries balances forward or emits an amount from logs alone.

- Base B-20 asset precompiles record no Keccak preimages. For the
  [asset variant](https://github.com/base/base/blob/05c325d16ae9b51509ed8176aade6c443715b273/crates/common/precompiles/src/b20_factory/variant.rs#L60-L69),
  test the [base.b20 namespace](https://github.com/base/base/blob/05c325d16ae9b51509ed8176aade6c443715b273/crates/common/precompiles/src/common/core_storage.rs#L11-L38)
  at offsets 4 (balances) and 5 (nested allowances). Only direct precompile
  leaf calls with exact input, return and log shapes qualify. Both verified
  holder keys must change by the signed transfer amounts. Every other write
  must be an explained approval or allowance debit. Existing read vetoes and
  write continuity checks still apply.
- Without a direct vote, a single transfer can append two MiniMe-style
  checkpoints. Both opening balances require pure keyed reads. Verify both
  length updates and array hashes, the exact index and block height in each
  new checkpoint, and both signed deltas. A transferFrom also needs a verified
  allowance debit. Any conflicting closing read drops the pair.
- A pair of single-word writes can instead have pure keyed closing reads on
  both sides. Each returned value and signed change must match the same
  field on both sides, either the top 96 bits above unchanged metadata or
  the bottom 64 bits under changing metadata. No mask is learned for other
  holders. A packed AAVE word without such evidence remains unknown.

[Captured transactions](tests/fixtures/v077/cases.json) cover all three
cases. [The four-network audit](https://github.com/pinax-network/substreams-evm-balances/pull/185)
lists the eight inclusive block ranges and observed holders. With no seeded
holders, the offline replay of those 152 blocks kept all 10,384 v0.7.6 rows
unchanged and added 49 Base and 10 Ethereum observations. The saved archive
sample confirmed 20 of the 59 previously omitted changes (12 Base, eight
Ethereum) plus two parent values. The other 37 additions matched independently
derived Base storage words. All 54 comparable in-block B-20 reads agreed.
The 39 sampled omissions left by v0.7.7 include all eight sampled changes to zero.
This targeted comparison does not establish population recall or live
qualification.

### Single-holder proofs since v0.7.8

When the earlier rules produce no rows, two patterns can prove one
candidate's closing balance. All the token's persisted writes must be in
one ordered transaction. Neither pattern selects a mapping for other holders.

- **Complete supply exit.** A keyed share balance advances its index and
  clears, and total shares fall by exactly the opening shares. Multiplying
  the shares by the old and new indices and rounding down in units of
  10^27 must reproduce the net burn and underlying payout. Their difference
  must equal the accrued interest. Keyed `scaledBalanceOf` reads bracket
  the burn. A final keyed `balanceOf` must return zero after the payout,
  with only the matching reserve income lookup at the same index. This
  proves a zero without valuing outstanding shares or inferring debt.
- **Dividend tracker mint.** Two separate keyed mappings must agree on
  both opening and closing amounts. The closing amount must equal the
  `setBalance` argument. The mint and supply increase must equal the
  change. The remaining writes must account for the dividend correction,
  claims and processing cursor. A setter without writes, an unexplained
  write or a conflicting amount invalidates the corresponding proof.

The [captured transactions](tests/fixtures/v078/cases.json) include a
negative AAVE case. At Ethereum block 26,617,605 the sender's low 104 bits
match the archive. Extracting 112 bits gives the same transfer delta and
a different closing balance. Without a keyed sender read, this block
cannot establish that field width. The recipient still gets its row.

On the same 152 saved blocks and unseeded candidate set as v0.7.7, all
10,443 ERC-20 observations were unchanged. The only additions were two
Base zeros (69,216,115 and 69,216,118) and a BSC mint (139,006,283).
[Archive checks](tests/fixtures/v078/archive.csv) at the block and parent
confirmed all three. Of the original 39 remaining sampled omissions, 36
remain, including six changes to zero. These counts describe the saved
sample only.

## Producer releases

`Block.ver` alone does not identify producer semantics. Producers on
firehose-tracer 5.5.0 and later, such as StreamingFast reth-bsc
v0.1.2-fh3.1-3 (released 2026-09-29), keep `Block.ver` 5 but change two
things this package reads
([#116](https://github.com/pinax-network/substreams-evm-balances/issues/116)):

- `Call.keccak_preimages` keeps only the preimages that explain a storage
  write of their transaction or system call. A `balanceOf` of a holder whose
  balance the transaction does not write usually records none.
- Once a transaction's internal calls pass 50 MiB of input, later calls keep
  only their 4-byte selector; once they pass 25 MiB of return data, later calls
  keep no return data. The two cuts are independent. A block whose encoding
  passes 1 GiB is then cut again with both limits halved, until it fits
  (`call_data_limit.rs` at `70497b7`). The flags that mark a cut call (`Call`
  fields 35 and 36) are not in substreams-ethereum 0.12.0, so this package
  sees only the shape.

At the owner's direction (2026-10-06), an unkeyed read still excludes its
contract when it calls out or contradicts the stored word, but it never
chooses the base, vouches for a holder or supplies a value. Since v0.7.4
(owner, 2026-10-17), a `balanceOf` call of the cut shape drops its contract's
rows for the block (rule 4) only where a cut was possible: in a `Block.ver` 5
transaction whose internal calls (failed, reverted and cut ones included)
record more than 25 MiB of input or 12.5 MiB of return data, the limits of
the first halving, or in a `Block.ver` 5 block of at least 64 MiB or 150M gas,
which a later halving needs. Every cut meets one of these bounds. Elsewhere
the call is a genuine 4-byte call, which a token compiled before Solidity 0.5
answers with `balanceOf(0)`, or one that returned nothing, and is neither a
read nor a doubt. The bounds are re-reviewed on every tracer release. They do
not stop a transaction that records 25 MiB of internal input on purpose from
dropping a token for its block. A longer input is read as
`balanceOf(input[16..36])`: arbitrage bots call `balanceOf(self)` with their
68-byte `transfer` buffer, and v0.7.3 dropped the whole token for the block on
every such call (156 of the 160 flagged calls in the 104 investigated drop
blocks; the others had 64 and 28 bytes). Each qualification records the reader
release (client and tracer version), not just `Block.ver`.

Since v0.7.2 (owner, 2026-10-14), a chosen word at or above 2^128 drops its
contract's rows for the block. Such a word holds another field next to the
balance that did not move in the block, such as a packed timestamp or
FiatToken v2.2's blacklist flag in bit 255, so the transfer deltas still match
but the word is not the balance. A live check against `balanceOf`
(`scripts/check-live-balances.ts`, 2026-10-14) found such words in 3 of 768
contracts over 100 Ethereum blocks and 1 of 830 over 300 Base blocks. Since
v0.7.5 (owner, 2026-11-04) such a word leaves only its holder without a row,
and the contract keeps the others. AaveTokenV3 keeps a delegating holder's
delegation mode in the word's top byte and a delegatee's delegated power
above its 104-bit balance, so v0.7.4 dropped AAVE in every block that wrote
such a word, the stkAAVE contract's included; on 2026-11-03, 258 of AAVE's
top 1,000 holders were stale for that reason
([ERC-20 quality](../../docs/quality-erc20.md#contract-blocks-dropped-by-the-inference)).
A holder whose real balance reaches 2^128 base units gets no row.

Since v0.7.3 the embedded [persistence rules](src/persist.rs), like
[`common/persist`](../../common/persist), recover the authorization boundary of
a failed SetCode (EIP-7702) transaction whose root call records `begin_ordinal`
0, as Arbitrum One's `Block.ver` 3 producer does for every root call: after the
sender's nonce record, each authorization's nonce and delegation code records
at consecutive ordinals (after the authority's creation when it is new), then
one ordinal that no record or call boundary takes. Any other shape still fails
the block. ERC-20 v0.7.2 failed Arbitrum One blocks 350,048,039, 400,015,655,
400,016,543, 450,044,117, 500,000,077 and 514,791,024 on it (its pre-release
noop failed in the 350M, 400M, 450M, 500M and head windows); v0.7.3 gives
v0.7.2's rows on every block v0.7.2 accepts. The captured transactions are the
`arbitrum-*-setcode.pb` fixtures in [`tests/fixtures/`](tests/fixtures/), with
their provenance in
[`arbitrum-setcode.json`](tests/fixtures/arbitrum-setcode.json); the
[native README](../../native/balances/README.md#failed-transactions) gives the
whole shape.

Since v0.7.4 a block that the rules refuse is retried once, outside them
([`src/setcode.rs`](src/setcode.rs)), as native v0.7.9 does in its own crate.
Geth and Nitro increment the sender's nonce from the transaction's nonce `n`
before they apply the authorization list, so the sender's own authorization
with nonce `n` never applies and leaves no record, and the Firehose tracer
leaves it unmarked because the root call has the sender's nonce change
`n -> n + 1`. The retry marks that authorization discarded on a copy of the
block when the shape is exact: a failed SetCode transaction whose root call
records `begin_ordinal` 0 and that the rules refuse; exactly one unmarked
authorization of the sender with the transaction's nonce; exactly one nonce
record of the sender from `n` to `n + 1`, at a positive ordinal; and then
either the rules accept the sender's other authorizations, or none is left
and the ordinal after the sender's nonce record is free, before the root
call's end, with no other nonce or code record of the sender before it. The
unchanged rules then resolve the copy, and inference takes their records of
it; a shape where only other authorities' authorizations are left still
fails, and blocks the rules accept never reach the retry. A failed
transaction persists no storage write or log, so the retry changes no row of
the block's other transactions. v0.7.3 failed Arbitrum One blocks
358,023,229, 360,021,045, 382,234,350, 420,239,048 and 472,773,590 on it;
v0.7.4 gives them 2, 4, 24, 4 and 0 rows, and the 4 of those 34 rows with an
RPC-era 1-minute bar at their block equal it. The five captured transactions
are the `arbitrum-*-failed-setcode.pb` fixtures in
[`tests/fixtures/v074/`](tests/fixtures/v074/), with their provenance in
[`cases.json`](tests/fixtures/v074/cases.json) (`setcode_transactions`).

## Measured

Measured with the inference source of 2026-10-05 (`68fe1ce`, package v0.2.0),
and the simulated 5.5.0 table with that of 2026-10-06 (`5a422b5`). Neither
table was re-run for later versions, v0.7.4 included; v0.7.4 was checked on
131 saved blocks instead ([history](#build-and-rust-tests)).

Offline replays of captured Extended BSC blocks. Each interval is scored against
every row the RPC reference package `erc20-balances-v0.3.4.spkg` (`8aaa03b5…`)
emitted for it, that is, its per-block candidate holders whose `balanceOf` call
succeeded. Row recall is exact rows over reference rows; value precision is
exact over exact plus wrong. No interval had an extra row or an error block.

| Blocks | Reference rows (tokens) | Emitted | Exact | Wrong | Row recall | Value precision |
| --- | --- | --- | --- | --- | --- | --- |
| 123,561,000–123,562,023 | 538,758 (3,428) | 338,371 | 338,357 | 14 | 62.80% | 99.996% |
| 122,288,006–122,289,029 | 190,651 (1,696) | 112,708 | 112,705 | 3 | 59.12% | 99.997% |
| 120,607,788–120,608,043 | 122,668 (1,460) | 72,781 | 72,778 | 3 | 59.33% | 99.996% |
| 104,727,168–104,727,231 | 25,854 (708) | 16,210 | 16,197 | 13 | 62.65% | 99.920% |
| 122,264,480–122,264,543 | 19,353 (509) | 11,331 | 11,331 | 0 | 58.55% | 100% |

The rules were tuned on the first interval. The second was scored by earlier
review rounds, so it is not a pristine holdout; the last three are full captures
of the same reference package, scored once after the rules were frozen.

- **Precision by token group.** The 425 tokens that had qualified layouts until
  [9b41c7f](#history) got no wrong row in any interval. On every other token,
  value precision is 99.983% (95% Clopper–Pearson lower bound 99.972%) and
  99.963% (99.893%) in the first two intervals, and 99.938% (99.899%) pooled over
  the last three. The 99.95% target is therefore not established beyond the
  tuning interval. 13 of the 16 wrong rows in the last three intervals are one
  reward token in one block.
- **What the wrong rows are.** All 33 are computed balances in blocks that do not
  show it: tokens whose `balanceOf` returns a nonzero value for an empty stored
  word, and reward tokens whose `balanceOf` adds holder state that the block
  neither moves nor reads.
- **Why recall stops near 60%.** The reference re-emits holders whose balance
  did not change in the block (the token itself, `tx.from`, approvers); these
  stay unknown unless a traced `balanceOf` covers them. Tokens that emit events
  without persisted balance writes (event-only, fake-balance or computed-only)
  are never inferred.

**Simulated firehose-tracer 5.5.0 blocks.** The same captures, with each
transaction's and system call's preimages filtered as that tracer does (a
scratch port of its `keccak_filter.rs` at `70497b7`; no call reached the
truncation limits). The [producer-release](#producer-releases) rules leave the
table above unchanged row for row.

| Blocks | Emitted | Exact | Wrong | Row recall | Value precision |
| --- | --- | --- | --- | --- | --- |
| 123,561,000–123,562,023 | 337,930 | 337,910 | 20 | 62.72% | 99.994% |
| 122,288,006–122,289,029 | 112,615 | 112,610 | 5 | 59.07% | 99.996% |
| 120,607,788–120,608,043 | 72,587 | 72,584 | 3 | 59.17% | 99.996% |
| 104,727,168–104,727,231 | 16,214 | 16,199 | 15 | 62.66% | 99.907% |
| 122,264,480–122,264,543 | 11,320 | 11,320 | 0 | 58.49% | 100% |

- **Lost rows.** 511, 137, 214, 17 and 11 rows that only an unkeyed read
  supplied. While unkeyed reads vetoed their contract, recall fell to 26–40%.
- **Added rows.** 70, 44, 20, 21 and 0 rows of contracts that a second holder
  mapping's preimage used to exclude; 6, 2, 0, 2 and 0 of them are wrong. Their
  `balanceOf` also reads that mapping, but its preimage is filtered, so the read
  looks keyed to the base alone.

These results do not establish any token's semantics outside the tested blocks
and holders.

## Limits

- **No carried state.** Unchanged holders stay unknown unless read in the block.
  Because a later block can drop a contract, a consumer that keeps the latest
  emitted amount can hold a stale value. In the first two intervals, 38 and 14
  reference rows were preceded by a different emitted value for the pair, and
  the final amount differed for 15 of 167,959 and 5 of 70,303 pairs.
- **No persisted write, no rows.** A contract without a persisted write in a
  block gets no rows, however many holders its events name.
- **Computed balances.** Reward, reflection, rebasing, scaled and
  constant-default balances are excluded only when the block shows it. On
  5.5.0 blocks it shows less: a `balanceOf` that also reads a second holder
  mapping usually keeps only the base's preimage. Only a tracer option that
  keeps read preimages would restore that exclusion. Tokens whose
  `balanceOf` is a function of the stored word (shares times a rate, credits
  divided by a rate, time decay, vesting) while every `Transfer` matches the
  stored delta vote exactly for that word, and their rows are wrong. A traced
  `balanceOf` in the block drops them, because it calls out or contradicts
  the word, and since v0.7.4 so does a traced `scaledBalanceOf` that reads
  the word; a holder whose word moves a thousand times more or less than its
  flow gets no row (rule 4; v0.7.4 dropped the token). Otherwise nothing in the block separates them from a
  plain token without a contract list, a code-hash list or RPC, all outside
  this package. Liquorice's lending-pool tokens (LLC* locked collateral, LD*
  debt) store and transfer shares, and their `balanceOf` is
  shares × (pool total + 1) / (supply + 1000), about a thousandth of the
  word. Their pool reads `scaledBalanceOf` on every repay, borrow,
  liquidation and locked-collateral withdrawal or transfer; from its code
  paths, that covers 3,672 of the 3,881 Liquorice token-blocks from
  2026-07-01 to Ethereum block 26,210,920 (94.6%). The other 209, a
  locked-collateral mint alone, still emit the share word. In seven sampled
  windows of 48,000–60,000 Ethereum blocks (about 1.3% of history), compared
  with the RPC era by `(contract, holder, block)` (read-only, 2026-10-17),
  twelve other contracts of this class had latest v0.7.3 rows that differ
  from the RPC era's, 3,832 of them at the RPC row's block; a lower bound:

  | Family | Contracts | `balanceOf` | Latest rows: differ / comparable (at the same block) |
  | --- | --- | --- | --- |
  | Shares × internal rate | gMOVE `0xc78dfe95…`, mMOVE `0x248c647d…`, fstMOVE `0xc7b26dbf…` | `_shares × shareRate() / BASE` | 437/618 (437), 143/145 (143), 280/358 (280) |
  | | Bracket brETH `0x3588e6cb…`, BBOR1 `0x7a859b5a…` | `convertToAssets(sharesOf(a), assetsPerShare())` | 548/567 (545), 407/407 (405) |
  | | Amplol `0xeadf1de2…` | `super.balanceOf × tvlBase() / 1e18` | 1193/2737 (1192) |
  | Mixed credits (since v0.7.5 a rebasing holder that moves gets no row, rule 4; v0.7.4 dropped the token for the block) | OUSD `0x2a8e1e67…`, OETH `0x856c4efb…` | credits × 1e18 / credits per token (1e18 for non-rebasing accounts) | 526/761 (120), 502/884 (156) |
  | Time or vesting | DBR `0xad038eb6…` | balance − accrued dues − debt × elapsed / 365 days | 630/1149 (198) |
  | | DICK `0xfdca7994…`, BENCH `0xf4e21623…`, ONE DAY `0xe216daf9…` (ERC-7660) | balance + releasable | 105/175 (76), 663/783 (267), 15/17 (13) |
- **Certification by exact votes alone.** When the real balance key is
  neither `pad(holder) || slot` nor Vyper's `slot || pad(holder)` (struct
  offsets, assembly hashing), another mapping that moves exactly, such as a
  cumulative `received[holder]`, can be emitted instead. A packed word is emitted whole when its other fields
  never change, or change on no more of the block's touches than those that move
  the balance alone.
- **Vyper tokens.** Since v0.7.4, Curve gauges and st-yETH move other holder
  maps (working balances, reward and weight maps) with every flow, so their
  rows are usually dropped as shadowed or tied: missing, not wrong. Curve's
  BoostV2 computes every holder's balance from the voting escrow and two
  `Point` structs (bias, slope, ts). Its `boost` frames are shadowed: the
  delegated points mismatch the flows. Its `checkpoint_user` frames lower a
  received bias by exactly the `Transfer(user, 0)` they emit, but also write
  the point's ts (and slope) right after it, which excludes the contract
  (rule 4); a traced `balanceOf` calls the voting escrow, which vetoes. No
  saved block has a BoostV2 write. A Yearn v3 vault computes only its own
  balance, a row that rule 6 never emits. A traced keyed `balanceOf(vault)`
  after the vault's last write that returns less than its word (shares still
  unlocking) contradicts it and drops all of the vault's rows for the block.
  Yearn v3's Solidity TokenizedStrategy computes its own balance the same
  way, and keeps its own row like any Solidity contract. On Ethereum blocks
  26,174,479, 26,194,925, 26,203,984 and 26,210,251, the 123 rows of Vyper
  tokens include 121 that equal the RPC era at the block; its 1-minute bars
  cannot pin the other 2, and only the vault's own row, which rule 6 never
  emits, is missing against an offline model of the rules.
- **FiatToken blacklists.** FiatToken v2.2, USDC on Ethereum, Base,
  Optimism, Polygon, Arbitrum One and Unichain, sets bit 255 of a holder's
  balance word on `blacklist` and clears it on `unBlacklist`, and its
  `balanceOf` masks the bit. Since v0.7.4, a traced `balanceOf` of the
  holder that follows the flag write, or precedes the write that clears it,
  does not contradict the stored word when it returns the word without bit
  255, that write changes only bit 255, and its frame emits `Blacklisted` or
  `UnBlacklisted` naming the holder. The read still checks the other 255
  bits of the word stored where it runs, and the token keeps its other
  rows. In v0.7.4 the holder got no row in that block; since v0.7.5 its row
  follows from its writes (rule 6), so a holder credited, blacklisted, read,
  unblacklisted, credited again and blacklisted again in one block gets the
  last credit's word. In v0.7.3 such a read dropped all of the token's rows
  for the block.
  Since v0.7.5 any other read that clears high bits of the word leaves only
  its holder without a row (rule 4); v0.7.4 dropped the token for the block.
  Without such a read, the flagged holder's write is unexplained and only
  that holder stays unknown, except since v0.7.5 when an explained write of
  the holder precedes the flag write in the block: the holder then gets that
  word (rule 6). On 2026-10-30 Circle blacklisted a holder in the block that
  credited it 33,005.12 USDC (Ethereum block 26,302,175), and v0.7.4 left it
  at its earlier 0.
- **Packed balance words.** Except for [paired transfers](#paired-transfers-since-v077), a holder
  whose word packs other fields above the balance gets no row while those fields are nonzero (rules 3 and 4): AAVE's
  delegating holders and delegatees, the stkAAVE contract among them, and
  USDG's accounts with a timestamp and an accumulator. Their rows stay at the
  last value a block emitted. Reading the low field would need the field's
  width, which only a layout gives. A word whose other fields happen to sit
  below bit 128, such as an AAVE delegatee's power under 0.17 AAVE, is
  emitted whole when its holder's transfers vote exactly, as before v0.7.5.
- **Other layouts (2026-11-05).** Replaying blocks of tokens that v0.7.5
  drops or never infers showed causes that no generic rule reads:
  FunFair's FUN keeps its balances in another contract
  (`0xe6a51bd4…`), so it has no write of its own; SOS (OpenDAO) stores each
  balance shifted left by 8 bits, so every holder's word moves by 256 times
  its flow; Base's `0xb2000000…` tokens are implemented by the client, with
  the code byte `0xef` and no Keccak preimages, under the protocol namespace
  [checked since v0.7.7](#paired-transfers-since-v077); and WUSD (Base) and sUSDe keep a per-holder deposit total
  struct next to the balance, which ties or shadows it in blocks where one
  holder's mint or burn is the token's only activity (since v0.7.6 sUSDe's
  cooldown struct no longer shadows it).
- **Polygon state syncs.** Polygon's `Block.ver` 3 state-sync transaction
  restarts the ordinals in each of its depth-1 calls
  ([native](../../native/balances/README.md#execution-order-v078)). Until
  v0.7.3, a contract with a storage word that the transaction writes in two
  or more of those calls, such as WPOL or WETH, failed the chain check by
  ordinal and got no rows in that block, and a write pattern that chains by
  ordinal to another final value was possible. Since v0.7.4 (owner,
  2026-10-17), the transaction's records are ordered by depth-1 call, then
  ordinal, when it has native v0.7.8's exact shape, checked over storage
  records as well as balance records (a bridge mint usually moves no native
  balance): among other conditions, every record of the transaction lies
  within its ordinals and its calls' ranges, and no record of the block
  outside it does. A transaction with the state-sync signature in any other
  layout drops every contract it writes or calls `balanceOf` of. On blocks
  20,007,040, 50,016,032 and 70,044,000, all 75 keys the state-sync
  transactions write chain in call order, the 34 written in two or more calls
  included, none of which chains by ordinal; the 18 `balanceOf` calls inside
  them return the word call order gives; and the 24 rows that v0.7.3 dropped
  there match the RPC era, checked from the nearest RPC-era observation and
  the transfers in between (the RPC era has no bar at those blocks). The
  producer's later numbering (blocks 73,439,280 to 73,440,255) and span-commit
  blocks were not re-checked over storage. On the nine Polygon blocks checked
  on 2026-10-14, no row was wrong (443 of 444 rows match
  `balanceOf`; the other is a computed balance from another transaction).
- **Guards from synthetic scenarios.** Inner mappings, dust votes,
  self-destruct, unbacked `Deposit` and `Mint`, large own mismatches and
  unexplained writes come from synthetic scenarios and change at most a few rows
  in these intervals.

## Build and Rust tests

```sh
cargo test --locked -p erc20-balances
make -C erc20/balances build schema   # release WASM and clickhouse/schema.sql
```

Committed spkgs come from CI's "Package hashes" artifact, not from a local
`make pack` (a macOS build has other module hashes than CI's Linux build).
Since v0.7.0 the package is `evm_balances_erc20`, with `map_events` and
`db_out`. Its latest committed spkg is `spkg/evm-balances-erc20-v0.7.9.spkg`
(from CI's artifact), not live-qualified. v0.7.1
decodes the block with a 1 GiB element budget instead of buffa's 32 MiB
default, which BSC block 43,772,003 (29.9 MB encoded) failed; it gives the
same rows on every block v0.7.0 decodes. v0.7.2 drops a contract's rows for
the block when a chosen word reaches 2^128, and otherwise gives v0.7.1's rows;
it was not released, and its committed spkg embeds the earlier schema. v0.7.3
recovers the SetCode boundary of Arbitrum One's `Block.ver` 3
([producer releases](#producer-releases)) and otherwise gives v0.7.2's rows;
its ClickHouse history keeps only the 1h, 4h, 1d and 1w bars the Token API
serves (owner, 2026-10-14), and the replay check and repair work in 1-hour
windows. v0.7.4 (owner, 2026-10-17) addresses the causes of stale and
missing rows that the investigation of 131 saved Ethereum, BSC and Polygon
blocks found in v0.7.3: it
reads `balanceOf` inputs longer than 36 bytes and doubts the cut shape only
where a cut was possible, lets native-backed WETH9 frames and TetherToken
destructions vote in a block without a `Transfer`, explains Tether's admin
writes, vouches for an unexplained write only with a later read, orders
Polygon state syncs by depth-1 call, and reads Vyper's key order (rules 1 to
6, [producer releases](#producer-releases), [limits](#limits)). It also
retries a block that the persistence rules refuse with a failed SetCode
transaction's unapplicable self-authorization marked discarded, and so
accepts five Arbitrum One blocks that v0.7.3 refused
([producer releases](#producer-releases)), and drops a contract whose
`scaledBalanceOf` reads the chosen mapping or whose chosen mapping moves a
thousand times more or less than a holder's flow (rule 4). On those
blocks it keeps 31,743 of the 31,745 rows of v0.7.3 with the same value,
drops the other two, the share words of Liquorice's LLCUSDC and LDWETH at
Ethereum block 25,852,210, whose RPC-era values are 7,975,146,307 and
563,115,926,388,786,128 (rule 4), and adds 16,363: 15,814 from long reads,
36 from WETH9 frames, 8 from Tether's admin events, 24 from Polygon state
syncs and 481 from Vyper tokens. Of those 48,106 rows, the 10,572 with an
RPC-era 1-minute bar at their block equal it; the other 37,534 were not
compared, among them 31,555 of the rows v0.7.3 also gives and 360 of the
481 Vyper rows. Because its rows differ
from v0.7.3's for past blocks, it is written to a new database,
`<chain>:evm-balances-erc20@v0.7.4`, by a full resync. v0.7.5 (owner,
2026-11-04) addresses the stale holders that the chain check of 2026-11-03
found ([ERC-20 quality](../../docs/quality-erc20.md#contract-blocks-dropped-by-the-inference)):
a word at or above 2^128, a rescaled delta and a read that clears the word's
high bits leave only their holder without a row, rescaled holders' large
mismatches no longer reject the base, and a FiatToken blacklist after an
explained write keeps that write's word (rules 3, 4 and 6). On the 24 blocks
of those stale holders, the 43 random recent blocks of six chains checked on
2026-11-04 and every committed fixture, it keeps every row of v0.7.4 with
the same value and adds 51, each equal to `balanceOf` at its block: 30 AAVE,
14 USDG, 5 OUSD and OETH, 1 USDC and 1 Base token whose own word holds an
address. It is written to `<chain>:evm-balances-erc20@v0.7.5`, by a full
resync. v0.7.6 (owner, 2026-11-05) adds three rules from replaying blocks of
tokens that v0.7.5 drops or never infers: Solady's key order (rule 2),
DSToken mints and burns without a `Transfer` (rule 2), counters beside a
single exact vote and packed structs beside the balance (rule 5). On 136
blocks and fixtures (the stale-holder and random blocks of v0.7.5, 19 blocks
of the newly investigated tokens) it keeps every v0.7.5 row with the same
value and adds 768, each equal to `balanceOf` at its block: 750 of Solady
tokens (pUSD, AERO and others), 11 from single exact votes (HEX among them),
6 beside packed structs (sUSDe, stkAAVE) and 1 from an MKR burn. Rows that
earlier versions left stale stay so until the holder moves; the
[stale-holder repair](clickhouse/examples/repair-stale-holders/) rewrites
them at one block. Since it
adds rows for past blocks, a v0.7.6 database is filled by a full resync; it
also continues a v0.7.5 or v0.7.4 database, as v0.7.5 does. Before v0.7.0 it was
`erc20_balances`:
`spkg/erc20-balances-v0.4.0.spkg` (package version v0.4.0; versions skip
v0.3.x, so no build can overwrite the v0.3.4 RPC reference). No Buf generation
is needed here; the public schema is already maintained by the shared `proto`
crate. The committed `spkg/erc20-balances-v0.1.0.spkg` (`532b571f…`,
2026-09-23) is the earlier layout package, which takes layouts as params; no
build writes to it. The inference source is packed (v0.2.0 and v0.4.0, below).
v0.4.0 has run in the BSC shadow of the retired combined package since
2026-10-13, and later builds in noops, backfills and the 2026-10-14 live
checks; none of this is live qualification
([#124](https://github.com/pinax-network/substreams-evm-balances/issues/124)).
A build is a new artifact and inherits none of the layout package's checks.
`spkg/erc20-balances-v0.3.4.spkg` is the immutable RPC reference. See
[rename provenance](../../docs/migration.md#module-rename). The committed
`spkg/erc20-balances-v0.2.0.spkg` (module `6539de92…`, Rust 1.88) predates the
[producer-release](#producer-releases) rules; v0.4.0 is the first build with
them
([#118](https://github.com/pinax-network/substreams-evm-balances/issues/118)).
The committed v0.4.0 is CI's canonical Linux build: WASM `17a847aa…`, module
`d8a9db86…`, not live-qualified.

Thin Rust tests call the package functions directly. They cover the rules on
synthetic blocks, the embedded persistence rules, which blocks fail, the
manifest shape, and captured block 122260950 against its saved same-block RPC
values; `tests/db_out.rs` covers the ClickHouse rows, the manifest wiring and
the embedded schema. On block 122260950, all 18 recorded `balanceOf` checks
match, and so do the 101 rows inferred for USDT, WBNB, USDC and BTCB. Without
the 383 preimages a 5.5.0 producer would not record
([`bsc-122260950-5.5.0-dropped-preimages.json`](tests/fixtures/bsc-122260950-5.5.0-dropped-preimages.json)),
13 of its `balanceOf` calls lose their holder's preimage and all 164 rows stay
the same. The tests of the embedded persistence rules also cover the captured
Arbitrum One SetCode transactions, and `tests/setcode.rs` the five whose
self-authorization cannot apply, which v0.7.3 refused: each block gives no
row alone and a token transfer's rows when it holds one. The v0.7.4 captures in
[`tests/fixtures/v074/`](tests/fixtures/v074/) are Ethereum, BSC and Polygon
blocks cut to one token's transactions, with their provenance and the RPC-era values at
each block in [`cases.json`](tests/fixtures/v074/cases.json); every recorded
RPC-era value equals its row. They include five blocks whose tokens v0.7.3
dropped on a 68-, 64- or 28-byte `balanceOf`, five Tether destructions and a
redemption whose holders v0.7.3 left at the old balance, two blocks whose
only USDT frame is a destruction, six blocks whose only WETH or WBNB
frames are WETH9 deposits or withdrawals, three Polygon state-sync blocks
whose tokens v0.7.3 dropped, and four blocks of Vyper tokens (scrvUSD, 3Crv,
CRV and crvUSD) that v0.7.3 did not infer, one of them a Yearn v3 report
whose vault gets no row of its own, even when a read after the report is
added, and the Liquorice transaction of Ethereum block 25,852,210, whose two
share tokens get no row because the pool's `scaledBalanceOf` calls read
their words, and two blocks of OUSD and OETH whose rebasing holder's
credits drop the token. The v0.7.5 captures in
[`tests/fixtures/v075/`](tests/fixtures/v075/), with
[`cases.json`](tests/fixtures/v075/cases.json), are two AAVE blocks (stkAAVE's
delegated word, a read that clears a delegating holder's top byte), two
Arbitrum One USDG blocks with packed accounts and the USDC blacklist after a
credit; each row that equals the full block's equals `balanceOf` at the
block. The v0.7.6 captures in
[`tests/fixtures/v076/`](tests/fixtures/v076/) (pUSD and AERO, an MKR burn
without a `Transfer`, HEX's `stakeStart`, sUSDe's `cooldownShares`) do the
same against v0.7.5. The
same test reads two
one-transaction WBNB captures of
[`tests/fixtures/wbnb-mutations/`](tests/fixtures/wbnb-mutations/), a nested
deposit and a withdrawal without a `Transfer`.

## History

Until [9b41c7f](https://github.com/pinax-network/substreams-evm-balances/tree/9b41c7f/erc20/balances),
`map_events` took caller-qualified storage layouts as params and failed closed
on any unreviewed write. That commit has the layout code, its tests and
fixtures, and the qualification documents and evidence for 425 BSC tokens. Its
last packed build is the committed v0.1.0 SPKG (2026-09-23), which predates the
typed-path and enumerable-set source at that commit. On 2026-10-05 the owner
replaced layouts with inference, as v0.2.0.

On the five intervals above, the two approaches compare as follows:

- inference gave the same value wherever both emitted a row for those tokens;
- inference added rows that all equal the reference;
- the layouts failed closed in two blocks, where inference failed none;
- inference took about 3 ms instead of about 77 ms per live block (native p50);
- the layouts emitted 3,333 rows in the second interval that inference leaves
  out, 3,299 of them from two tokens without persisted balance writes (22, 5, 1
  and 3 in the other intervals).

The qualification host tools were removed earlier; see
[`6dade89`](https://github.com/pinax-network/substreams-evm-balances/tree/6dade8957887c0c278cfa8da6bef61b9cc22f534/erc20/balances/tools).
