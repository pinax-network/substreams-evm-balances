//! Verify each forwarded operation, including its complete ordered write
//! set. Reads can contradict a write, but never create an observation.
use super::{eth, Address, Word, AAVE};
use anyhow::{bail, ensure, Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use substreams::scalar::BigInt;
use tiny_keccak::{Hasher, Keccak};

const TRANSFER: [u8; 4] = [0xa9, 0x05, 0x9c, 0xbb];
const TRANSFER_FROM: [u8; 4] = [0x23, 0xb8, 0x72, 0xdd];
const APPROVE: [u8; 4] = [0x09, 0x5e, 0xa7, 0xb3];
const BALANCE_OF: [u8; 4] = [0x70, 0xa0, 0x82, 0x31];

fn keccak(bytes: &[u8]) -> Word {
    let mut hash = Keccak::v256();
    let mut result = [0; 32];
    hash.update(bytes);
    hash.finalize(&mut result);
    result
}

/// Require the exact Solidity mapping preimage in this storage frame.
/// A nested allowance must prove both hashes, including the owner prefix.
fn mapping(call: &eth::Call, owner: Address, slot: Word) -> Result<Word> {
    let mut preimage = [0; 64];
    preimage[12..32].copy_from_slice(&owner);
    preimage[32..].copy_from_slice(&slot);
    let key = keccak(&preimage);
    let recorded = call.keccak_preimages.get(&hex::encode(key)).context("missing AAVE mapping preimage")?;
    ensure!(recorded.eq_ignore_ascii_case(&hex::encode(preimage)), "wrong AAVE mapping preimage");
    Ok(key)
}

fn address(bytes: &[u8]) -> Result<Address> {
    ensure!(bytes.len() == 32 && bytes[..12] == [0; 12], "bad address padding");
    Ok(bytes[12..].try_into()?)
}

// AaveTokenV3 stores 104 balance bits below two 72-bit power fields
// and an 8-bit delegation mode. ABI words and storage are big endian.
fn balance(word: &Word) -> u128 {
    let mut bytes = [0; 16];
    bytes[3..].copy_from_slice(&word[19..]);
    u128::from_be_bytes(bytes)
}

fn amount(bytes: &[u8]) -> Result<u128> {
    let word: Word = bytes.try_into()?;
    ensure!(word[..19] == [0; 19], "AAVE amount exceeds 104 bits");
    Ok(balance(&word))
}

fn event(log: &eth::Log, signature: &[u8], from: Address, to: Address, data: &[u8]) -> Result<()> {
    let [topic, first, second] = log.topics.as_slice() else {
        bail!("invalid AAVE event topics")
    };
    ensure!(
        log.address == AAVE && *topic == keccak(signature) && address(first)? == from && address(second)? == to && log.data == data,
        "AAVE event mismatch"
    );
    Ok(())
}

#[derive(Default)]
pub(super) struct Ledger {
    words: BTreeMap<Word, Word>,
    // Includes read-only holders, who are never emitted.
    observed: BTreeMap<Address, u128>,
    written: BTreeSet<Address>,
}

impl Ledger {
    fn write(&mut self, change: &eth::StorageChange, key: Word) -> Result<(Word, Word)> {
        ensure!(change.address == AAVE && change.key == key, "unexpected AAVE storage key");
        let old: Word = change.old_value.as_slice().try_into()?;
        let new: Word = change.new_value.as_slice().try_into()?;
        ensure!(self.words.insert(key, new).is_none_or(|previous| previous == old), "discontinuous AAVE storage");
        Ok((old, new))
    }

    fn holder(&mut self, call: &eth::Call, change: &eth::StorageChange, owner: Address, delta: i128) -> Result<()> {
        let (old, new) = self.write(change, mapping(call, owner, [0; 32])?)?;
        ensure!(old[..19] == new[..19], "unsupported AAVE delegation change");
        let (before, after) = (balance(&old), balance(&new));
        ensure!(after as i128 - before as i128 == delta, "AAVE balance delta mismatch");
        ensure!(
            self.observed.insert(owner, after).is_none_or(|seen| seen == before),
            "contradictory AAVE balance read"
        );
        if before != after {
            self.written.insert(owner);
        }
        Ok(())
    }

    fn allowance(&mut self, call: &eth::Call, change: &eth::StorageChange, log: &eth::Log, owner: Address, spender: Address) -> Result<(Word, Word)> {
        let mut slot = [0; 32];
        slot[31] = 1;
        let key = mapping(call, spender, mapping(call, owner, slot)?)?;
        let (before, after) = self.write(change, key)?;
        event(log, b"Approval(address,address,uint256)", owner, spender, &after)?;
        ensure!(
            call.begin_ordinal < change.ordinal && change.ordinal < log.ordinal && log.ordinal < call.end_ordinal,
            "unordered Approval"
        );
        Ok((before, after))
    }

    pub(super) fn apply(&mut self, proxy: &eth::Call, call: &eth::Call) -> Result<()> {
        let (method, args) = call.input.split_at_checked(4).context("missing AAVE selector")?;
        let writes = call.storage_changes.as_slice();
        let logs = call.logs.as_slice();
        if method == BALANCE_OF {
            ensure!(writes.is_empty() && logs.is_empty(), "balanceOf with effects");
            let owner = address(args)?;
            let value = amount(&call.return_data)?;
            ensure!(
                self.observed.insert(owner, value).is_none_or(|previous| previous == value),
                "contradictory AAVE balance read"
            );
            return Ok(());
        }
        let caller: Address = proxy.caller.as_slice().try_into()?;
        let mut yes = [0; 32];
        yes[31] = 1;
        ensure!(
            proxy.call_type == eth::CallType::Call && caller != [0; 20] && call.return_data == yes,
            "unsuccessful AAVE call"
        );
        let (from, args) = if method == TRANSFER_FROM {
            let (owner, args) = args.split_at_checked(32).context("missing transferFrom owner")?;
            (address(owner)?, args)
        } else {
            ensure!(method == APPROVE || method == TRANSFER, "unreviewed AAVE operation");
            (caller, args)
        };
        let (to, value) = args.split_at_checked(32).context("missing recipient")?;
        let to = address(to)?;
        ensure!(from != [0; 20] && to != [0; 20] && value.len() == 32, "invalid AAVE arguments");
        if method == APPROVE {
            let ([write], [approval]) = (writes, logs) else {
                bail!("unexplained approve effects")
            };
            let (_, after) = self.allowance(call, write, approval, from, to)?;
            ensure!(after == value, "approve amount mismatch");
            return Ok(());
        }
        let delta = amount(value)? as i128;
        let (debit, credit, transfer, start) = match (writes, logs) {
            ([debit, credit], [transfer]) => (debit, credit, transfer, call.begin_ordinal),
            ([allowance, debit, credit], [approval, transfer]) if method == TRANSFER_FROM => {
                let (before, after) = self.allowance(call, allowance, approval, from, caller)?;
                let spent = BigInt::from_unsigned_bytes_be(&before) - BigInt::from_unsigned_bytes_be(&after);
                ensure!(spent == BigInt::from_unsigned_bytes_be(value), "unexpected allowance debit");
                (debit, credit, transfer, approval.ordinal)
            }
            _ => bail!("unexplained AAVE transfer effects"),
        };
        ensure!(
            start < debit.ordinal && debit.ordinal < credit.ordinal && credit.ordinal < transfer.ordinal && transfer.ordinal < call.end_ordinal,
            "unordered AAVE transfer"
        );
        event(transfer, b"Transfer(address,address,uint256)", from, to, value)?;
        self.holder(call, debit, from, -delta)?;
        self.holder(call, credit, to, delta)
    }

    pub(super) fn closes(self) -> impl Iterator<Item = (Address, u128)> {
        self.observed.into_iter().filter(move |(owner, _)| self.written.contains(owner))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_low_104_bits_belong_to_the_holder() {
        let mut packed = [0xff; 32];
        assert_eq!(balance(&packed), (1u128 << 104) - 1);
        assert!(amount(&packed).is_err());
        packed[19..].fill(0);
        assert_eq!(balance(&packed), 0);
        packed[19] = 0x80;
        assert_eq!(balance(&packed), 1u128 << 103);
        packed[..19].fill(0);
        assert_eq!(amount(&packed).unwrap(), 1u128 << 103);
    }
}
