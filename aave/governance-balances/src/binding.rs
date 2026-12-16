//! A stateless map cannot learn that an earlier block upgraded a proxy.
//! Bind both ends of every accepted block to a reviewed mainnet history.
use super::{eth, Word};
use anyhow::{ensure, Result};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    chain_id: u64,
    windows: Vec<Window>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Window {
    first_block: u64,
    parent_hash: String,
    block_hashes: Vec<String>,
}

/// Explicit Ethereum mainnet block and parent identities. An empty set is disabled.
pub struct Config(BTreeMap<u64, (Word, Word)>);

fn hash(value: &str) -> Result<Word> {
    let mut bytes = [0; 32];
    hex::decode_to_slice(value.strip_prefix("0x").unwrap_or(""), &mut bytes)?;
    ensure!(bytes != [0; 32], "zero block hash");
    Ok(bytes)
}

/// Read non-overlapping windows in ascending order. Gaps confer no coverage.
pub fn parse(params: &str) -> Result<Config> {
    let Params { chain_id, windows } = serde_json::from_str(params)?;
    ensure!(chain_id == 1, "AAVE governance requires Ethereum mainnet");
    let mut blocks = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for window in windows {
        let first = window.first_block;
        ensure!(first > 0 && !window.block_hashes.is_empty(), "empty or invalid AAVE window");
        let mut parent = hash(&window.parent_hash)?;
        if let Some((&last, &(_, previous))) = blocks.last_key_value() {
            ensure!(first > last, "unordered or overlapping AAVE windows");
            if first - 1 == last {
                ensure!(parent == previous, "disconnected AAVE windows");
            } else {
                ensure!(seen.insert(parent), "repeated window parent");
            }
        } else {
            seen.insert(parent);
        }
        for (offset, value) in window.block_hashes.iter().enumerate() {
            let number = first.checked_add(offset as u64).ok_or_else(|| anyhow::anyhow!("block number overflow"))?;
            let id = hash(value)?;
            ensure!(seen.insert(id), "repeated AAVE block hash");
            blocks.insert(number, (parent, id));
            parent = id;
        }
    }
    Ok(Config(blocks))
}

impl Config {
    pub(super) fn active(&self, block: &eth::Block) -> Result<bool> {
        let Some((parent, id)) = self.0.get(&block.number) else { return Ok(false) };
        ensure!(
            block.ver == 5 && block.detail_level == eth::block::DetailLevel::DetaillevelExtended,
            "requires Extended v5"
        );
        let header = block.header.as_option().ok_or_else(|| anyhow::anyhow!("missing header"))?;
        ensure!(
            header.number == block.number && block.hash == *id && header.hash == *id && header.parent_hash == *parent,
            "unreviewed AAVE block or parent"
        );
        ensure!(
            header.state_root.len() == 32 && header.timestamp.as_option().is_some_and(|t| t.seconds > 0),
            "incomplete block header"
        );
        // A transaction-filtered stream may retain the real block ID while
        // omitting the last debit. Require the full receipt gas sequence.
        let mut gas = 0u64;
        for (index, tx) in block.transaction_traces.iter().enumerate() {
            ensure!(
                tx.index as usize == index && (1..=3).contains(&tx.status.to_i32()) && tx.hash.len() == 32 && !tx.calls.is_empty(),
                "incomplete transaction trace"
            );
            gas = gas.checked_add(tx.gas_used).ok_or_else(|| anyhow::anyhow!("gas overflow"))?;
            ensure!(
                tx.gas_used > 0 && tx.receipt.as_option().is_some_and(|r| r.cumulative_gas_used == gas),
                "incomplete transaction receipts"
            );
        }
        ensure!(gas == header.gas_used, "missing transaction traces");
        Ok(true)
    }
}
