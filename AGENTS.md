# Repository guidance

This repository, `pinax-network/substreams-evm-balances` (renamed from
`substreams-evm-extended` on 2026-10-13), contains the EVM balance Substreams
that consume Firehose **Extended** blocks. The Rust workspace members are the
shared protobuf crate, the shared `common/persist` persisted-effect rules, the
`common/epochs` schedule helper, and the packages `erc20/balances`,
`native/balances`, `aave/balance-state`, `compound-v2/balance-state`,
`compound-v3/balance-state`, `lido/balance-state` and `erc4626/balance-state`.
At the owner's direction (2026-10-13) DEX code lives in
`pinax-network/substreams-evm-dex` and transfer events in
`pinax-network/substreams-evm-transfers`: `dex/pool-state` and `erc20/events`
moved there with their history, and `evm/executions` and `aave/actions` were
removed. All four remain in this repository's history at `ca00aba`.

The repository holds Substreams package code only: map crates (the two
balance packages with their `db_out`), manifests, SQL, Makefiles, regression
tests and fixtures. Host-side diagnostic tools, reference models and harnesses were
removed on 2026-10-03. They remain in git history at `6dade89`, which the
dated evidence documents refer to. Do not add new tool crates or CLI harnesses.
The one exception is `scripts/check-live-balances.ts` (owner, 2026-10-14): a
Bun script with no dependencies that streams a package's `map_events` over
recent blocks with `substreams run` and compares every emitted balance with
`balanceOf` or `eth_getBalance` at the same block. Running it is a live step
(see Evidence). It reads its endpoints and API key from the environment and
never prints them. The second exception is `scripts/check-db-native-balances`
(owner, 2026-11-03): a sampler and a Python script with no dependencies that
check sampled rows of a native balances database against `eth_getBalance` at
each row's block and, where Etherscan's free tier serves the chain, against
Etherscan; read-only, and a live step like the first. Its ERC-20 counterpart,
`scripts/check-db-erc20-balances` (owner, 2026-11-03), is one Python script
with no dependencies that checks an ERC-20 balances database against
`balanceOf` at each sampled row's block and at head, transfer recipients
for missing rows, top tokens' `totalSupply()` and Etherscan; read-only, and
a live step too.

## Production boundary

- Keep one RPC-free `map_events` module per map package and the shared
  `evm.balances.v1` output for balance packages: `Events` for ERC-20 and, at
  the owner's direction (2026-10-13), `NativeEvents` for native, which is
  `Events` without the always-absent contract (field 1 reserved, the same
  bytes). Preserve the canonical balances protobuf field numbers and wire
  types; do not introduce a custom storage protobuf or map cache. Protocol balance-state packages emit the
  companion `evm.balance_state.v1.Events` instead, never a replacement for
  `Balance.amount`. `erc20/balances` keeps its embedded copy of the
  persistence rules; `common/persist` must not diverge from it.
- Require Extended block data. The protocol balance-state packages also
  require explicit, independently qualified layouts and
  bindings (markets, epochs, vaults, pools). Except in `erc20/balances` (next
  item), unknown writes and unreviewed runtime or dependency changes must fail
  closed.
- `erc20/balances` is inference only, at the owner's direction (2026-10-05):
  `map_events(block)` takes no params or layouts and infers transfer-guided
  balances for every contract from the block's persisted storage. It stays
  RPC-free with bounded per-block work. A block fails only when it is not a
  complete Extended block or the persistence rules cannot resolve it, also
  after the one retry that v0.7.4 takes outside them, as native v0.7.9 does,
  with a failed SetCode transaction's unapplicable self-authorization marked
  discarded; inference never fails a block and drops a contract's rows for
  the block on any doubt about the contract. Since v0.7.5 (owner,
  2026-11-04) a doubt about one holder's word, a word at or above 2^128, a
  delta a thousand times off its flow or a `balanceOf` that clears the
  word's high bits, drops only that holder's row, and a FiatToken blacklist
  flag written after an explained transfer keeps the transfer's word.
  Since v0.7.6 (owner, 2026-11-05) Solady's key order `keccak(holder ||
  0^8 || seed)` is a base, a DSToken `mint`/`burn` (MKR) votes in a block
  without a `Transfer` when its writes and calls are exactly the shape, and
  one non-dust exact vote suffices to ignore counters in other mappings,
  and a mismatch of at least a thousand times the flow that is no whole
  multiple of it (a packed struct, sUSDe's cooldown) never shadows the base.
  Undetected computed balances remain possible: its rows are measured, not
  qualified. Its candidates are the RPC reference's `(contract, holder)`
  pairs, except that Tether `Issue`/`Redeem` name the emitting frame's sender
  and TrueCurrency's 2-topic `DestroyedBlackFunds` names its holder (owner,
  2026-10-17). `Deposit`/`Withdrawal`/`Mint`/`Burn` do not vote, except a
  native-backed WETH9 deposit or withdrawal and a TetherToken
  `destroyBlackFunds` frame in a block where the contract has no `Transfer`
  flow (owner, 2026-10-17). It also reads Vyper's `HashMap` key order,
  `keccak(slot || pad(holder))`, as a base of its own, under which a
  contract's own row is never emitted, because Yearn v3 vaults compute
  `balanceOf(self)` (owner, 2026-10-17). The former layout path, with its tests, fixtures and qualification
  evidence, is in git history at `9b41c7f`. Its last packed build is the
  committed `spkg/erc20-balances-v0.1.0.spkg` (2026-09-23), which predates the
  typed-path and enumerable-set source at `9b41c7f`. The inference package was
  `erc20_balances` v0.4.0 (v0.2.0 until the Rust 1.99.0 batch, #118); versions
  skipped v0.3.x so that no build can overwrite the RPC reference
  `spkg/erc20-balances-v0.3.4.spkg`. Since v0.7.0 it is `evm_balances_erc20`.
- `Block.ver` alone does not identify producer semantics. Producers on
  firehose-tracer 5.5.0 and later keep `Block.ver` 5 but record only the Keccak
  preimages that explain a storage write, and cut call data past
  per-transaction limits (#116). At the owner's direction (2026-10-06),
  `erc20/balances` lets a `balanceOf` without a preimage of the holder's key
  under a base (Solidity's `pad(holder) || slot` or, since v0.7.4, Vyper's
  `slot || pad(holder)`; owner, 2026-10-17) only veto (on a call out or a
  contradicted stored word). It drops a
  contract's rows for the block on a successful `balanceOf` call that keeps
  only its 4-byte selector or has no return data, the shape a producer leaves
  when it cuts a call, only where a cut was possible: a `Block.ver` 5
  transaction or block past the tracer's cut bounds. A longer input is read as
  `balanceOf(input[16..36])` (owner, 2026-10-17). Each qualification records
  the reader release (client and tracer version), not just `Block.ver`.
- The two balance packages each ship their `map_events` and a `db_out` in one
  spkg (owner, 2026-10-13): `native/balances` is `evm_balances_native`, written
  to `<chain>:evm-balances-native@<version>`, and `erc20/balances` is
  `evm_balances_erc20`, written to `<chain>:evm-balances-erc20@<version>`.
  Each version and database moves on its own, so an ERC-20 change never
  resyncs native, and a native refusal never stops ERC-20. The combined
  `evm-balances` package (one `db_out` for both, until v0.6.1, 2026-10-05 to
  2026-10-13) is retired; its source is at `5101e32`. Each `db_out` writes its
  half of the substreams-evm ClickHouse tables with the row format of upstream
  `db_out` at substreams-evm@`cb8607f`: tables, keys, columns and value
  encoding. It encodes them with `substreams-database-change` 5.0.0, where
  every field also carries `update_op = UPDATE_OP_SET`; upstream's 3.0.0 has no
  such field, and the SQL sink reads only a CREATE field's name and value. Each
  package's `clickhouse/schema.*.sql` are upstream's files byte for byte,
  except its half of `schema.1.table.balances.sql` (the two halves rejoin it)
  and its historical view, which keeps only the 1h, 4h, 1d and 1w intervals
  the Token API serves (owner, 2026-10-14: schema changes that stay backward
  compatible for the Token API may ship in v0.7.x); its manifest's `sink:`
  section embeds their concatenation. Each package keeps
  its own copy of the row helpers. A `db_out` adds no store, params or RPC. Do
  not add other `db_out` or database-change modules, or custom sinks. The map
  outputs remain the contract for external native sinks; local sink state
  belongs under `out/`. The sinks run with `--undo-buffer-size`, as the Token
  API live sinks do (BSC: 5), not `--final-blocks-only` (owner, 2026-10-13): a
  fork deeper than the buffer stops the sink and leaves the rows it wrote for
  the orphaned blocks, an accepted risk. See `docs/clickhouse.md`.
- `native/balances` is params-free at the owner's direction (2026-10-06):
  `map_events(block)` has no producer-version gate or manifest network allowlist.
  Keep its complete Extended-block, failed-transaction reason and persisted
  balance continuity checks. Its only continuity exceptions are recognized
  producer shapes with a captured fixture: the self-transfer pair (BSC,
  HyperEVM), the `Block.ver` 3 fee pool payout (BSC), the self-destruct
  debit that a `Block.ver` 3 producer omits (Ethereum, Polygon),
  self-destruct to itself (Ethereum), the self-destruct credit of an account
  created in the transaction (Ethereum), the repeated self-destruct withdraw
  (Arbitrum One) and the fee vault credit after a vault withdrawal (Base);
  since v0.7.9 (2026-10-17, for the owner's resync of Arbitrum One and Base)
  also the repeated withdraw of an account that self-destructs to itself
  since ArbOS 20 and the withdraw of a self-destruct to itself before ArbOS 20
  (Arbitrum One, the ArbOS version read from the block's internal
  transaction and mix digest), the repeated withdraw across a new
  beneficiary's creation (Arbitrum One) and the fee vault credit after a
  transfer into the vault (Base); since v0.7.10 (2026-10-18) also the
  repeated withdraw after the burn of an account created in its transaction
  that self-destructs to itself (Arbitrum One; like the other repeated
  withdraws, not gated by ArbOS version); since v0.7.11 (2026-10-20) also the
  self-destruct debit in a call without the self-destruct flag, which
  Polygon's `Block.ver` 3 producer leaves from Napoli for an account not
  created in its transaction (not gated; unlike v0.7.9 and v0.7.10 this
  changes rows of blocks that earlier releases accept; at the owner's
  direction a `SUICIDE_REFUND` in a call without the flag in any other shape
  fails the block), and since v0.7.12 (2026-10-30, owner's choice) also
  after the account's own earlier records in its transaction, which chain
  into the debit (such as the value credit before the self-destruct, on
  which v0.7.11's Polygon backfill stopped; in a Bor state-sync transaction
  any other record of the account still fails the block). Reduce records by ordinal, except a
  recognized Polygon `Block.ver` 3 state-sync transaction: by depth-1 call,
  then ordinal. Of a failed transaction, persist the shared rules' gas
  records and, each in its exact shape with a captured fixture, what the
  chain keeps whatever the outcome: a blob transaction's blob fee (BNB
  Chain); the base-fee `BURN` (Polygon);
  the fee transfers and the ArbOS settlements of failed retries and retryable
  submissions (Arbitrum One); a deposit's mint (OP stack). Fail the block on
  any other balance move of a failed Arbitrum deposit, submission, retry or
  internal transaction, on any other record of a failed transaction's root
  call that moves a balance outside its execution, and on a self-destruct to
  itself recorded as debit, refund and repeat (Arbitrum One's order), which
  would chain to a wrong zero, outside the exact shape dropped since ArbOS
  20. A shape that chains with a wrong balance passes every noop; only
  same-block RPC checks find it. The shared rules recover a failed SetCode
  transaction's authorization boundary when its root call records
  `begin_ordinal` 0 (Arbitrum One's `Block.ver` 3) only from the exact shape
  of its authorization records. Since v0.7.9, when the shared rules refuse a
  block, native takes the sender's own authorization with the transaction's
  nonce, which cannot apply and which the producer leaves unmarked, as
  discarded, outside the shared rules, which are unchanged; ERC-20 v0.7.4
  takes the same correction in its own crate. An OP-stack deposit recorded
  without a status, calls, receipt or gas runs no code, so ERC-20 v0.7.9
  accepts it; its trace does not show its mint, so native v0.7.13 accepts only
  a listed hash whose mint was read from the chain as zero. The
  versions, blocks and fixtures of each rule are in the
  [native README](native/balances/README.md#persistence-and-fail-closed-rules).
  Since v0.7.0 block 0 emits the genesis allocations when every balance
  record in it is a `GENESIS_BALANCE` from zero. Accepting a block is not
  network qualification; network-specific persistence work remains separate.
  Both packages default to `network: bsc` for routing. A production-mode
  stream runs whole 1,000-block segments, so where a network's Extended
  blocks begin after genesis, start it at the first whole segment of them
  (Optimism 105,236,000, Arbitrum One 22,208,000).
- Host-side qualification can use RPC. Production balance processing cannot.

## Evidence

- **Live use** (owner's rule, #121). Every live Substreams, Firehose, RPC or
  sink step needs the owner's explicit OK for that step. Endpoints that are
  available (BSC resumed on 2026-09-22), an earlier OK or a historical report
  authorize nothing new. Keep credentials (`SUBSTREAMS_API_KEY`, RPC URLs,
  sink DSNs) in environment variables only, and never print access-bearing
  endpoint URLs or secrets into logs or evidence. Other documents point here
  instead of restating this rule.
- Verify new work ad hoc (for example in clickhouse-local or with scratch
  queries), and report the method and results in the pull request. Keep
  regression tests in Rust inside the package crates.
- Preserve captured fixtures, source/runtime bindings, failed attempts and
  historical evidence: in the tree, or at a cited commit when the owner removes
  a package path (the `erc20/balances` layout path: `9b41c7f`; the per-package
  CLI native-sink ClickHouse paths: `cb62110`; `dex/pool-state`,
  `erc20/events`, `evm/executions` and `aave/actions`: `ca00aba`). Use fresh
  output directories for new live checks.
- Compare with the immutable canonical RPC reference package. Distinguish newly
  built packages from historical package digests rather than rewriting evidence.
- Coverage claims must state the tested interval and initialized observed-holder
  set. Matching samples do not establish universal token or global-holder support.

## Validation

Use the pinned Rust toolchain and lockfile. `rust-toolchain.toml` pins Rust
1.99.0 exactly, with rustfmt, Clippy and the wasm32 target, and CI installs
from it, so there is no second pin. Pin a point release, never a minor
version: the WASM embeds `/rustc/<commit>`, so a new point release changes
every module hash. Offline validation consists of formatting, workspace
library/binary tests, Clippy for all targets on the host and wasm32 (only
wasm32 compiles the handlers), a WASM workspace check and rustdoc, all with
warnings denied. Live RPC, stream and holder checks are separate from offline
CI.

CI's "Package hashes" job builds `native/balances` and `erc20/balances` on
Linux through their Makefiles, with the checksum-pinned substreams CLI
v1.22.0. It fails unless each committed `spkg/<name>-<version>.spkg` carries
the module hashes of its source, and each embedded schema equals its
`make -C <package> schema`. A PR that changes one of these WASMs therefore
bumps its version and commits the repacked spkg in the same PR. That job's Linux build is canonical (2026-10-06): a macOS build
of the same source gives other module hashes, because cargo's symbol
metadata includes the host and LTO then merges functions differently. Take
committed spkgs from the job's `packages` artifact, not from a local pack.
Compare module hashes, never spkg sha256: an edited README changes the spkg
bytes, and with substreams CLI v1.22.0 so does every pack of a manifest with
several `networks:` entries (streamingfast/substreams#978). Today's
single-network packages do pack byte-identically across CI runs. Each balance
package is released on its own (owner, 2026-10-13), by a tag equal to its spkg
name, `evm-balances-native-v<version>` or `evm-balances-erc20-v<version>`, cut
after the spkg is committed. `release.yml` publishes the CI-built spkg with the
notes of `.github/release-notes/<native|erc20>.md`: what is included and how to
deploy it, no hash file (README, Releases). The plain `v<version>` tags and the
`evm-balances` releases before v0.7.0 belong to the retired combined package. A
release states that it is not live-qualified unless dated evidence names its
module hashes.

Before tagging a release, run a pre-release noop (owner, 2026-10-14) of the
CI-built spkg from the PR's `packages` artifact, whose module hashes are the
release's: `substreams run <spkg> db_out -e <chain>.substreams.pinax.network:443
--noop-mode --production-mode --limit-processed-blocks 0 -s <start> -t <stop>`
(the default limit of 10,000 blocks would stop a longer window). Cover every
hard fork of each network the package targets, the range where the latest
refusals appeared, and the latest blocks before the live sink's start block.
The standing windows are in `docs/prerelease-noop-windows.json` (2026-11-04):
run them all, add the segments that file names for the release (each chain's
last segment below its head, and the blocks the release investigated), and
append those in the release's record. A deterministic refusal ends the run with `error from block <n>`; fix it and
rerun before tagging. The full-history noops of the released package still
run before any ClickHouse write.

The workspace is on substreams 0.8.0, substreams-ethereum 0.12.0 and buffa
0.9.2 (2026-10-05). `proto/src/pb` is generated from `proto/v1` by `buf
generate` in `proto/` (`buf.gen.yaml`: the `buf.build/anthropics/buffa` plugin
v0.9.2, the version and options the SDK crates use); regenerate it rather than
editing it. Only `pb/mod.rs` is written by hand. A `db_out` links every
message of the `proto` crate into its WASM through buffa's `json` feature, so
`evm.balance_state.v1` sits behind the crate's default `balance-state`
feature, which the two balance packages turn off: an edit to the balance-state
messages then cannot change their hashes. The types of the packages that left
on 2026-10-13 were removed with v0.7.0. The SQL sink's descriptors are the
committed `spkg/evm-balances-sink-protodefs-v0.1.0.spkg`, built from
`proto/sink`.

Package Makefiles build WASM with `--locked` and the `RUSTFLAGS` of the
root `build.mk`, which remap the checkout, `CARGO_HOME` and the Rust sources
(`--remap-path-prefix`). WASM and module hashes then depend only on the source
and the pinned toolchain, not on the checkout directory, the user, or whether
rust-src is installed, and RUSTFLAGS set in the shell are ignored. Keep this
in every WASM build. Handlers
decode their input with buffa's default limits
(32 MiB of repeated elements per block); the measured headroom is in the
dated [substreams 0.8.0 section](docs/history/handoff-2026-09-21-to-2026-10-06.md#substreams-080-2026-10-05)
of the 2026-09-21 to 2026-10-06 handoff. The exception is `map_events` in
`native/balances` (since v0.7.4) and `erc20/balances` (since v0.7.1): it
decodes its block itself with a 1 GiB element budget (`decode_block`),
because BSC block 43,772,003 (29.9 MB encoded) failed the default decode.
