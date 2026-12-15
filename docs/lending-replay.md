# Lending balance replay, 2026-12-15

These checks compare three RPC-free maps with read-only archive observations.
The [balance-state contract](balance-state-contract.md) separates the
holder's stored units from the shared market inputs that determine its
current value. Each map emits those inputs and a block clock. The Rust tests
evaluate amounts locally using integer arithmetic. No map binds a market by
default, and none writes a database or publishes a balance table.

## Samples

| Map | Complete Extended v5 blocks | Observed holders | Archive comparisons |
| --- | --- | ---: | ---: |
| [Aave V3](../aave/balance-state/README.md#bsc-archive-checks-and-offline-replay-2026-12-15) | 1,024 on BSC, 122,288,006–122,289,029 | 3 | 10 aBnbUSDT or aBnbUSDC balances |
| [Compound V2](../compound-v2/balance-state/README.md#ethereum-replay) | 6 on Ethereum, centered on 26,612,388 and 26,616,603 | 3 | 9 cETH or cUSDC share counts and underlying equivalents |
| [Compound V3](../compound-v3/balance-state/README.md#ethereum-replay) | 12 on Ethereum, centered on 26,616,012, 26,616,099, 26,616,819 and 26,617,026 | 5 | 15 USDC Comet supply and borrow amounts |

Each comparison is one holder, market and block, regardless of the number of
getters. All 34 matched. BSC observations use a selected block and its parent.
Each Ethereum window includes the parent, transaction block and following
idle block. Sixteen earlier Ethereum blocks at 26,610,415–26,610,421 and
26,617,601–26,617,609 served as inactive controls. No historical holder set
was preloaded. Gaps between windows confer no coverage.

For a separate comparison, the immutable ERC-20 v0.3.4 package selected
11 of the 34 holder and block combinations for `balanceOf` calls. The
reference decoder reproduced all 11 amounts using the saved responses.
The remaining 23 included idle observations and a borrower with zero
supply. The reference does not compute debt or underlying equivalents.
The direct archive comparisons above cover those metrics.

## What the checks caught

- Aave scaled units can stay unchanged as the reserve index rises. For a
  daily close, retain the holder units and evaluate at the last canonical
  block of the UTC day using the applicable rate and rounding revision.
- The two V2 jump models have identical slot layouts and different compiled
  annualization constants. Compiling their verified sources with solc 0.5.16
  reproduced the deployed runtime bytes, including metadata. The cToken
  pointer and all five model slots, including the owner, matched archive
  getters at all six heights. The offline tests recheck the pointer, four
  rate inputs, annualization constant, and runtime and block identities.
  The replay also checks an account receiving and redeeming shares in one
  transaction and a cETH redemption to zero.
- Comet stores signed principal. Evaluate supply and debt separately at the
  target timestamp. In the borrower sample the supply remained zero as debt
  grew. These checks do not cover collateral or rewards.

## Reproduce the offline checks

From the repository root, use the pinned toolchain and lockfile.

```sh
cargo test --locked -p aave-balance-state -p compound-v2-balance-state -p compound-v3-balance-state
for family in aave compound-v2 compound-v3; do
  make -C "$family/balance-state" pack
done
```

The tests use the checked-in block or transaction fixtures and frozen getter
responses. The CI artifact `lending-maps` contains all three Linux packages,
WASM files and checksums. Full-block replay additionally requires the
original payloads identified in the package evidence. A transaction slice
is useful for regression testing only. The sampled slices were compared
with the complete block outputs during qualification.

## Before enabling a market

Verify the reader and tracer releases for each source era. The captures
identify Extended v5, which alone does not specify producer behavior.
Establish the real activation and upgrade boundaries of all dependencies,
including the relevant proxy, underlying and rate model. The replay window
starts are test boundaries. Check each transition with the target Linux
package and verify state initialization, invalidation, rollback and
recovery across gaps. Only then can a consumer evaluate historical
positions from retained state. A missing holder is unknown until initialized.
