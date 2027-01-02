# Native and ERC-20 block coverage, 2026-12-13

Both Core replays matched the shipped Substreams maps on all 19,130 observations.
An independent archive check found **59 missing ERC-20 updates** across 35
network and contract pairs, including eight transitions to zero. The ERC-20
map and Core can agree while a holder's last known balance stays stale. The native
check found no missing observations in the captured changes.

This is a targeted sample. It cannot estimate the fraction of all holders
missed or establish coverage outside these blocks. It does not exercise the
live sink, historical database state or daily aggregation.

## Saved Extended blocks

The two windows straddle midnight UTC on December 12 and 13 respectively.
Heights are inclusive. Each window started with no seeded holders and no
state carried in from the other window. Counts are per block and holder,
including contract for ERC-20. Across blocks, the maps observed 5,507 distinct
network and native account pairs and 7,475 network, token and holder triples.

| Network | First window | Second window | Blocks | Native | ERC-20 | Reference probes |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| Ethereum | 26610415–26610421 | 26617601–26617609 | 16 | 4,584 | 4,943 | 12,653 |
| Base | 69216112–69216124 | 69648112–69648126 | 28 | 701 | 682 | 1,250 |
| BSC | 138814485–138814497 | 139006281–139006295 | 28 | 2,705 | 4,735 | 7,236 |
| Unichain | 66285205–66285243 | 66371605–66371645 | 80 | 756 | 24 | 44 |
| Total | | | 152 | 8,746 | 10,384 | 21,183 |

### Shipped maps and Core

The inputs were saved final Firehose responses. The check ran the committed
WASM from [these packages](https://github.com/pinax-network/substreams-evm-balances/tree/df854c56d762e4c4c4ef7ee7d1553a2bf8a0f8a4/spkg)
locally on the original Extended block bytes, independently of Core.

| Package | Module | Module hash |
| --- | --- | --- |
| `evm-balances-native-v0.7.12` | `map_events` | `eb0673e89b685f47d616033ee04a8d7f2e13f703` |
| `evm-balances-erc20-v0.7.6` | `map_events` | `08a4d0ab0a39b01e9ecc3cf67b393b4ed9f61fe3` |
| `erc20-balances-v0.3.4` | `map_balance_changes` | `eec800ee3affba7dbfcee75da0c7e570ec2d733f` |

The comparison read the Delta snapshots of `native_balances` and
`erc20_balances` for two local firehose-parquet runs,
[v1.11.1](https://github.com/pinax-network/firehose-parquet/tree/v1.11.1)
and the [raw Parquet replay](https://github.com/pinax-network/firehose-parquet/commit/32105a5a827c1016e6a75871391c7904240699b7).
DuckDB `EXCEPT ALL` in both directions compared network, window, asset, block
number and hash, timestamp in microseconds, UTC date, contract where applicable,
address and raw amount. Both comparisons were empty. The maps emitted 639
native and 1,710 ERC-20 zero balances.

[blocks.csv](blocks.csv) gives the block hash, SHA-256 of the original
`Any.value` payload, row counts, reference probe counts and a digest per
asset. To verify a replay, group by network, block and asset. Format each
observation as `contract,address,amount\n` with lowercase `0x` addresses,
an empty contract for native and an unsigned decimal amount. Sort the full
lines lexicographically, concatenate without a header and SHA-256 the UTF-8
bytes. A group with no rows hashes the empty string.

### Independent native check

A separate protobuf reader enumerated 29,656 native balance changes. Of
those, 292 reverted transfers were absent from raw Parquet and 60 more
changes were marked reverted. The remaining 29,304 included 312 block-level
effects. For failed transactions the check retained gas movements and fee
credits. For successful transactions it retained non-reverted changes.

Starting from each observed opening amount, applying the signed changes in
order reproduced all 8,746 closing amounts with no duplicates, missing or
extra rows. This includes 692 accounts closing a block at their opening
amount. Successive changes agreed within each window. The check also
reconciled 4,132 value-bearing calls or creations, 256 withdrawals and 6,321
gas-paying transactions, including 218 failed transactions. A change absent
from the original block could escape this check.

### Finding ERC-20 candidates

The immutable v0.3.4 reference's transfer and token maps fed
`map_balance_changes` offline. This enumerated **probes**, with no calls to
the reference's RPC balance lookup. Its 21,183 keys covered all 10,384
emitted rows and represented 16,399 distinct network, contract and holder
triples across the windows.

An independent log scan counted positive, non-self `Transfer` events in
successful transactions with three topics, two padded addresses and one
32-byte value. It excluded zero-address holders and summed incoming less
outgoing amounts by block, contract and holder. The 10,799 probes without
an emitted row split into four groups.

| Signal at the probe | Count |
| --- | ---: |
| No qualifying transfer for this holder | 5,169 |
| Qualifying transfers netted to zero | 48 |
| Nonzero net, no changing persisted storage at the emitter | 5,447 |
| Nonzero net, changing persisted storage at the emitter | 135 |

[candidates.csv](candidates.csv) lists the last group. An emitter write can
belong to a different holder or another field. A log alone cannot establish
a change in `balanceOf`. Separately, a slot-3 mapping check of WETH on
Ethereum and Base and WBNB on BSC matched all 1,190 observed balance writes
in that check, including 22 without a qualifying transfer.

## Archive checks

[checks.csv](checks.csv) records all **100 distinct pairs**. For each one,
the archive block hashes at the sampled height and its parent matched the
saved block and parent IDs. We read `eth_getBalance` for native and called
`balanceOf(address)` with `eth_call` for tokens at both heights. Each
network contributed four emitted native and four emitted token controls
across both windows. All 32 closing balances and all 16 native openings
matched.

The other 68 pairs had no emitted row. We selected 62 from the 135
candidates, covering all 37 network and contract pairs, favoring different
contracts, later reads and matching storage deltas. We also sampled six
holders whose emitters had no changing write. None of those six showed a
confirmed change. Four were unchanged and two were inconclusive.

The table covers only the candidates with a changing storage write.

| Network | Candidates | Checked | Omitted | Contracts with omissions | Omitted zeros | Unchanged | Inconclusive |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Ethereum | 39 | 24 | 24 | 13 | 2 | 0 | 0 |
| Base | 40 | 16 | 16 | 9 | 4 | 0 | 0 |
| BSC | 56 | 22 | 19 | 13 | 2 | 2 | 1 |
| Unichain | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| Total | 135 | 62 | 59 | 35 | 8 | 2 | 1 |

The 73 untested candidates remain unclassified. Unichain had only 24 emitted
ERC-20 rows in these windows.

Join files on `network,block_num`, adding `contract,address` for holder
observations. Read amounts as decimal strings in raw units. Empty means
absent or unknown. A literal `0` is an observed zero.

- `before` and `after` are archive results at the parent and sampled
  block. `emitted` is the shipped map's closing amount. An omission requires
  two valid, unequal readings and no row. One empty response, one
  nonstandard return and one RPC error on BSC remain inconclusive.
- `net_transfer` is the signed event sum for absent rows. `late_read` is
  a successful in-block balance read after the emitter's last changing
  persisted write. `storage_word` is a candidate closing word whose
  whole-word change matched the event sum. These are diagnostic signals.
  They can include caller-dependent results or packed fields.
- `inference` describes an observed rejection in a scratch trace of
  [the pinned inference code](https://github.com/pinax-network/substreams-evm-balances/blob/df854c56d762e4c4c4ef7ee7d1553a2bf8a0f8a4/erc20/balances/src/infer.rs).
  The trace reproduced every original emitted key and amount. A row can
  fail additional checks. These labels are local to this report.

| Trace label | Confirmed omissions | Evidence |
| --- | ---: | --- |
| `no_exact` | 33 | No exact mapping vote in a call frame |
| `no_votes` | 12 | No mapping tallied |
| `external_call` | 7 | A balance read called another contract |
| `multiple_holder_keys` | 2 | A holder read used multiple keys |
| `shadowed` | 2 | Competing mappings needed more read evidence |
| `tie` | 1 | Tied mapping choice |
| `high_bits` | 1 | Word exceeded the high-bit guard |
| `no_direct_write` | 1 | No holder write under the chosen mapping |

## What to test next

For 13 of the 59 omissions the net transfer amount differed from the
archive change. Adding event sums to the last known balance would be wrong
in those cases. All 25 available late reads among the 59 matched the closing
balance, but these reads were favored in sampling. In BSC block 138814495,
relaxing a multiple-key check still left another holder whose read was one
unit higher than its stored word. Keep the safeguards while testing these
more specific cases.

[storage.csv](storage.csv) preserves 19 storage words for 15 confirmed
omissions. `block_num` identifies the check, `write_block` the actual write,
and `first_old` and `last_new` the opening and closing words in that block.

- On **Base**, twelve changes across five `0xb200…` contracts each matched
  one distinct storage key by both amounts. None of the 68 writes at
  those contracts had a Keccak preimage in the writing frame of the saved
  Extended block. A scan of Solidity and Vyper slots 0–255, the OpenZeppelin
  ERC-7201 ERC-20 layout and the common Solady seed did not derive the keys.
  Replaying the same bytes cannot restore absent preimages. Establish a
  holder-to-key rule independently before using these `amount_match` rows.
- For **LDO at Ethereum block 26610421**, two holders had a `length` word at
  `k = keccak256(pad32(holder) || pad32(8))` that increased by one. The
  `checkpoint` at `keccak256(k) + length - 1` for each closing length
  stored the block number in the low 128 bits and the archive balance in
  the high 128 bits. The preceding checkpoints were written in 26610420
  and matched the parent balances.
- For **AAVE at Ethereum block 26617605**, the low 104 bits of the `packed` word
  at `keccak256(pad32(holder) || pad32(0))` matched both readings. One
  observation cannot establish a safe mask width or stability across upgrades.

### Recount offline

Run this DuckDB query in the evidence directory. The CSVs support checking
the published counts without network access. Recomputing map digests
requires the original Extended payloads, which are not bundled here.

```sql
SELECT network, selection, result, count(*) AS pairs,
       count(DISTINCT contract) AS contracts,
       count(*) FILTER (WHERE result = 'omitted' AND "after" = '0') AS missed_zeros,
       count(*) FILTER (WHERE result = 'omitted'
           AND "after"::BIGNUM - "before"::BIGNUM <> net_transfer::BIGNUM) AS wrong_deltas
FROM read_csv('checks.csv', all_varchar = true)
GROUP BY network, selection, result
ORDER BY network, selection, result
```
