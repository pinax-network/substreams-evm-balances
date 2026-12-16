//! Standalone end-of-block AAVE governance token observations. The Ethereum
//! proxy and implementation are fixed. Callers qualify the block identities
//! separately. No storage layout is inferred or shared with other tokens.
mod binding;
mod layout;

use anyhow::{ensure, Result};
pub use binding::{parse, Config};
use evm_persist::{self as persist, Ctx, Scope};
use proto::pb::evm::balances::v1::{Balance, Events};
use substreams_ethereum::pb::eth::v2 as eth;

type Address = [u8; 20];
type Word = [u8; 32];

// Ethereum AAVE proxy and the implementation reviewed for this layout.
const AAVE: Address = [
    0x7f, 0xc6, 0x65, 0x00, 0xc8, 0x4a, 0x76, 0xad, 0x7e, 0x9c, 0x93, 0x43, 0x7b, 0xfc, 0x5a, 0xc3, 0x3e, 0x2d, 0xda, 0xe9,
];
const IMPLEMENTATION: Address = [
    0x5d, 0x4a, 0xa7, 0x8b, 0x08, 0xbc, 0x7c, 0x53, 0x0e, 0x21, 0xbf, 0x74, 0x47, 0x98, 0x8b, 0x1b, 0xe7, 0x99, 0x13, 0x22,
];
const IMPLEMENTATION_SLOT: Word = [
    0x36, 0x08, 0x94, 0xa1, 0x3b, 0xa1, 0xa3, 0x21, 0x06, 0x67, 0xc8, 0x28, 0x49, 0x2d, 0xb9, 0x8d, 0xca, 0x3e, 0x20, 0x76, 0xcc, 0x37, 0x35, 0xa9, 0x20, 0xa3,
    0xca, 0x50, 0x5d, 0x38, 0x2b, 0xbc,
];

fn bound(address: &[u8]) -> bool {
    address == AAVE || address == IMPLEMENTATION
}

/// Count all persisted proxy writes independently of call decoding. Refuse
/// pointer writes before any reduction, including no-ops and restorations.
#[derive(Default)]
struct Effects {
    invalidated: bool,
    writes: usize,
}

impl persist::Sink for Effects {
    fn storage(&mut self, change: &eth::StorageChange, ctx: Ctx) {
        if change.address == AAVE {
            self.invalidated |= ctx.scope != Scope::Tx || change.key == IMPLEMENTATION_SLOT;
            self.writes += 1;
        } else if change.address == IMPLEMENTATION {
            self.invalidated = true;
        }
    }
    fn storage_noop(&mut self, change: &eth::StorageChange, ctx: Ctx) {
        self.storage(change, ctx);
    }
    fn code(&mut self, change: &eth::CodeChange, _: Ctx) {
        self.invalidated |= bound(&change.address);
    }
    fn nonce(&mut self, _: &eth::NonceChange, _: Ctx) {}
    fn balance(&mut self, _: &eth::BalanceChange, _: Ctx) {}
}

fn executed(call: &eth::Call) -> bool {
    call.executed_code
        && call.address_delegates_to.is_none()
        && !call.status_reverted
        && !call.status_failed
        && !call.state_reverted
        && !call.suicide
        && call.value.as_option().is_none_or(|v| v.bytes.iter().all(|b| *b == 0))
}

fn forwarded(proxy: &eth::Call, implementation: &eth::Call) -> bool {
    (proxy.call_type == eth::CallType::Call || proxy.call_type == eth::CallType::Static)
        && proxy.caller.len() == 20
        && executed(proxy)
        && executed(implementation)
        && proxy.storage_changes.is_empty()
        && proxy.logs.is_empty()
        && implementation.call_type == eth::CallType::Delegate
        && implementation.address == IMPLEMENTATION
        && implementation.caller == AAVE
        && implementation.parent_index == proxy.index
        && implementation.index > proxy.index
        && proxy.depth.checked_add(1) == Some(implementation.depth)
        && proxy.begin_ordinal < implementation.begin_ordinal
        && implementation.begin_ordinal < implementation.end_ordinal
        && implementation.end_ordinal < proxy.end_ordinal
        && proxy.input == implementation.input
        && proxy.return_data == implementation.return_data
}

fn unrelated(c: &eth::Call) -> bool {
    !bound(&c.address) && c.caller != AAVE && !c.logs.iter().any(|log| log.address == AAVE)
}

/// Project one final Extended block. Outside the configured windows there
/// are no observations. An inconsistency inside a window rejects the block.
pub fn project(block: &eth::Block, config: &Config) -> Result<Events> {
    if !config.active(block)? {
        return Ok(Events::default());
    }
    let mut effects = Effects::default();
    persist::collect_block(block, &mut effects)?;
    ensure!(!effects.invalidated, "AAVE binding invalidated");
    ensure!(
        block.system_calls.iter().all(|c| c.state_reverted || unrelated(c)),
        "unsupported AAVE system call"
    );
    let mut ledger = layout::Ledger::default();
    let mut accounted = 0;
    let mut last = 0;
    for tx in &block.transaction_traces {
        let receipt = tx.receipt.as_option().ok_or_else(|| anyhow::anyhow!("missing receipt"))?;
        let mut events = receipt.logs.iter().filter(|log| log.address == AAVE);
        if persist::is_failed(tx) {
            ensure!(events.next().is_none(), "AAVE event in failed transaction receipt");
            continue;
        }
        let mut calls = tx.calls.iter().peekable();
        while let Some(proxy) = calls.next() {
            if proxy.state_reverted || unrelated(proxy) {
                continue;
            }
            ensure!(proxy.address == AAVE, "unbound AAVE call or event");
            let implementation = calls.next().ok_or_else(|| anyhow::anyhow!("missing AAVE implementation call"))?;
            ensure!(forwarded(proxy, implementation), "unreviewed AAVE delegation");
            ensure!(
                last < proxy.begin_ordinal && calls.peek().is_none_or(|c| c.begin_ordinal > proxy.end_ordinal),
                "unordered or nested AAVE calls"
            );
            ledger.apply(proxy, implementation)?;
            for log in &implementation.logs {
                ensure!(events.next() == Some(log), "AAVE event disagrees with receipt");
            }
            accounted += implementation.storage_changes.len();
            last = proxy.end_ordinal;
        }
        ensure!(events.next().is_none(), "unexplained AAVE receipt event");
    }
    ensure!(accounted == effects.writes, "unexplained AAVE writes");
    let balances = ledger
        .closes()
        .map(|(holder, amount)| Balance {
            contract: Some(AAVE.to_vec()),
            address: holder.to_vec(),
            amount: amount.to_string(),
        })
        .collect();
    Ok(Events { balances })
}

#[cfg(target_arch = "wasm32")]
#[allow(clippy::not_unsafe_ptr_arg_deref)]
mod handler {
    use super::*;
    #[substreams::handlers::map]
    fn map_events(params: String, block: eth::Block) -> Result<Events, substreams::errors::Error> {
        project(&block, &parse(&params)?)
    }
}
