//! Verify each forwarded operation, including its complete ordered write
//! set. Reads can contradict a write, but never create an observation.
use super::{eth, Address, Word, AAVE};
use anyhow::{bail, ensure, Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use substreams::scalar::BigInt;
use substreams_abis::standard::erc20::{events, functions};
use substreams_ethereum::{Event, Function};
use tiny_keccak::{Hasher, Keccak};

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

// The generated bindings read the fields present. Round-trip each call to
// reject trailing data and nonzero address padding as well.
fn canonical<T: Function>(call: &eth::Call) -> Result<T> {
    let decoded = T::decode(call).map_err(anyhow::Error::msg)?;
    ensure!(decoded.encode() == call.input, "noncanonical AAVE calldata");
    Ok(decoded)
}

fn event<T: Event>(log: &eth::Log) -> Result<T> {
    ensure!(
        log.address == AAVE && T::match_log(log) && log.topics.iter().skip(1).all(|t| t.len() == 32 && t[..12] == [0; 12]),
        "invalid AAVE event"
    );
    T::decode(log).map_err(anyhow::Error::msg)
}

// AaveTokenV3 stores 104 balance bits below two 72-bit power fields
// and an 8-bit delegation mode. ABI words and storage are big endian.
fn balance(word: &Word) -> u128 {
    let mut bytes = [0; 16];
    bytes[3..].copy_from_slice(&word[19..]);
    u128::from_be_bytes(bytes)
}

// Only call this on ABI-decoded unsigned amounts. Allowances retain all 256 bits.
fn amount(value: &BigInt) -> Result<u128> {
    ensure!(value.bits() <= 104, "AAVE amount exceeds 104 bits");
    let (_, bytes) = value.to_bytes_be();
    let mut word = [0; 16];
    word[16 - bytes.len()..].copy_from_slice(&bytes);
    Ok(u128::from_be_bytes(word))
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
        let approval: events::Approval = event(log)?;
        ensure!(
            approval.owner == owner && approval.spender == spender && approval.value == BigInt::from_unsigned_bytes_be(&after),
            "AAVE Approval mismatch"
        );
        ensure!(
            call.begin_ordinal < change.ordinal && change.ordinal < log.ordinal && log.ordinal < call.end_ordinal,
            "unordered Approval"
        );
        Ok((before, after))
    }

    pub(super) fn apply(&mut self, proxy: &eth::Call, call: &eth::Call) -> Result<()> {
        let writes = call.storage_changes.as_slice();
        let logs = call.logs.as_slice();
        ensure!(call.return_data.len() == 32, "invalid AAVE return length");
        if functions::BalanceOf::match_call(call) {
            ensure!(writes.is_empty() && logs.is_empty(), "balanceOf with effects");
            let read: functions::BalanceOf = canonical(call)?;
            let owner = read.account.as_slice().try_into()?;
            let value = amount(&functions::BalanceOf::output_call(call).map_err(anyhow::Error::msg)?)?;
            ensure!(
                self.observed.insert(owner, value).is_none_or(|previous| previous == value),
                "contradictory AAVE balance read"
            );
            return Ok(());
        }
        let caller: Address = proxy.caller.as_slice().try_into()?;
        ensure!(proxy.call_type == eth::CallType::Call && caller != [0; 20], "invalid AAVE caller");
        if functions::Approve::match_call(call) {
            let args: functions::Approve = canonical(call)?;
            let spender: Address = args.spender.as_slice().try_into()?;
            ensure!(
                spender != [0; 20] && functions::Approve::output_call(call).map_err(anyhow::Error::msg)?,
                "invalid approve"
            );
            let ([write], [approval]) = (writes, logs) else {
                bail!("unexplained approve effects")
            };
            let (_, after) = self.allowance(call, write, approval, caller, spender)?;
            ensure!(BigInt::from_unsigned_bytes_be(&after) == args.amount, "approve amount mismatch");
            return Ok(());
        }
        let delegated = functions::TransferFrom::match_call(call);
        let (from, to, value, success) = if delegated {
            let args: functions::TransferFrom = canonical(call)?;
            (
                args.from.as_slice().try_into()?,
                args.to,
                args.amount,
                functions::TransferFrom::output_call(call),
            )
        } else {
            ensure!(functions::Transfer::match_call(call), "unreviewed AAVE operation");
            let args: functions::Transfer = canonical(call)?;
            (caller, args.to, args.amount, functions::Transfer::output_call(call))
        };
        let to: Address = to.as_slice().try_into()?;
        ensure!(from != [0; 20] && to != [0; 20] && success.map_err(anyhow::Error::msg)?, "invalid transfer");
        let delta = amount(&value)? as i128;
        let (debit, credit, transfer, start) = match (writes, logs) {
            ([debit, credit], [transfer]) => (debit, credit, transfer, call.begin_ordinal),
            ([allowance, debit, credit], [approval, transfer]) if delegated => {
                let (before, after) = self.allowance(call, allowance, approval, from, caller)?;
                let spent = BigInt::from_unsigned_bytes_be(&before) - BigInt::from_unsigned_bytes_be(&after);
                ensure!(spent == value, "unexpected allowance debit");
                (debit, credit, transfer, approval.ordinal)
            }
            _ => bail!("unexplained AAVE transfer effects"),
        };
        ensure!(
            start < debit.ordinal && debit.ordinal < credit.ordinal && credit.ordinal < transfer.ordinal && transfer.ordinal < call.end_ordinal,
            "unordered AAVE transfer"
        );
        let event: events::Transfer = event(transfer)?;
        ensure!(event.from == from && event.to == to && event.value == value, "AAVE Transfer mismatch");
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
        assert!(amount(&BigInt::from_unsigned_bytes_be(&packed)).is_err());
        packed[19..].fill(0);
        assert_eq!(balance(&packed), 0);
        packed[19] = 0x80;
        assert_eq!(balance(&packed), 1u128 << 103);
        packed[..19].fill(0);
        assert_eq!(amount(&BigInt::from_unsigned_bytes_be(&packed)).unwrap(), 1u128 << 103);
    }
}
