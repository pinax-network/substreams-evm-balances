# AAVE governance balances

This standalone Substreams map reads the AAVE governance token on Ethereum
mainnet. It emits one `evm.balances.v1.Balance` per holder with an observed
balance change in a block, inside the usual `evm.balances.v1.Events`.
The amount is the closing balance in base units. A zero close and a return
to the opening balance after an intermediate change both count.
The [aToken package](../balance-state/) handles a different asset.

## Use the map offline

From the workspace root, run

```sh
make -C aave/governance-balances test
make -C aave/governance-balances pack
substreams info out/aave-governance-balances-v0.1.0.spkg
```

The only module is `map_events`. It accepts JSON parameters and a complete,
final Extended v5 `sf.ethereum.type.v2.Block`. It has no RPC calls, store or
database sink. Its default `{"chain_id":1,"windows":[]}` emits nothing.
For a local replay, supply the contents of
[mainnet-sample.json](mainnet-sample.json) as the first input. Rust callers
can reuse `parse(params)` and call `project(&block, &config)` for each block.

Each window pins the first height, its parent hash and one block hash per
consecutive height. Windows must be ordered and disjoint. Outside a window
there are no rows. An identity mismatch at a selected height or inconsistent
evidence fails the entire block. The map expects unfiltered traces and checks
transaction indices, receipt gas totals and AAVE events against the receipts.

## What the decoder verifies

The map uses the generated `substreams_abis::standard::erc20` bindings
for `transfer`, `transferFrom`, `approve`, `balanceOf`, `Transfer` and
`Approval`. It checks canonical calldata, return lengths and indexed address
padding in addition to decoding. Only the local map interprets storage.
The token named `tokens::erc20::aave` in version 2.0.0 is a bridge contract.

| Ethereum binding | Address |
| --- | --- |
| AAVE proxy | `0x7fc66500c84a76ad7e9c93437bfc5ac33e2ddae9` |
| Reviewed delegate implementation | `0x5d4aa78b08bc7c530e21bf7447988b1be7991322` |

The Solidity mapping at slot 0 indexes holders by
`keccak256(pad32(holder) || uint256(0))`. The low 104 bits are the balance.
The upper 152 bits hold two 72-bit delegation powers and an 8-bit mode.
[Aave's voting strategy](https://github.com/aave-dao/aave-governance-v3/blob/main/src/contracts/voting/VotingStrategy.sol#L79-L92)
reads the same packed word. A transfer delta alone cannot identify that
boundary. Applying this mask to arbitrary ERC-20 contracts would be unsafe.

For successful, persisted calls the map checks the proxy and delegate frames,
calldata, return values, event sequence, Keccak preimages, complete storage
words and both signed transfer deltas. A `transferFrom` may also debit a
nested slot 1 allowance. The map verifies the corresponding `Approval` and
both allowance preimages. Approvals alone emit nothing. A `balanceOf` read
can contradict a value and fail the block but cannot create a row.

The map rejects unreviewed operations, changes to delegation bits, code
changes, EIP-7702 redirects, writes to the EIP-1967 implementation slot
(even if later restored), and unexplained proxy writes. It assumes a trusted
producer. A block hash cannot authenticate the contents of a supplied trace.
The map cannot discover earlier upgrades or independently fetch runtime code.
Before adding any window, verify the producer and tracer versions, completeness,
canonical ancestry, implementation history and runtime hashes for that window.
A different implementation needs its own layout review and regression tests.

## Replay evidence and limits

The sample covers 26,610,415–26,610,421 and 26,617,601–26,617,609 inclusive.
A replay of the 16 original Ethereum blocks found 66 holder writes and 11
allowance writes. The 41 closing balances across 25 observed holders matched
an independent reduction of raw v2 storage changes. The generic ERC-20 v0.7.8
map emitted 38 of those rows with identical amounts. The other three all
belong to `0x25f2226b597e8f9514b3f68f00f494cf4f286491`.

| Block | Recovered closing balance in base units |
| ---: | ---: |
| 26,610,419 | 553919112250144195997321 |
| 26,617,605 | 553755474303855409037081 |
| 26,617,607 | 553755468127761897932781 |

[Recorded fixtures](tests/fixtures/cases.json) include source and runtime
digests. The [previous archive sample](../../erc20/balances/tests/fixtures/v078/archive.csv)
covers seven holder/block pairs and their parents, including all three
recoveries. Runtime checks cover those six heights. The checked-in protobuf
slices preserve original transaction bytes. Tests reject these partial blocks
as input, then reindex the selected transactions and recompute gas totals
in memory for isolated regressions. Full-block replay is separate.

No historical holder set was seeded. These observations establish neither
global coverage nor live qualification. The map leaves both production
packages unchanged. A downstream consumer must reconcile the overlapping
rows on chain, block hash, token and holder, requiring equal amounts before
deduplicating. Appending both outputs directly would double-count holders.
