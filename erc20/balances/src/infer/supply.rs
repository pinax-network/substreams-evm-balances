//! A full, indexed supply burn can prove a zero without valuing any
//! outstanding shares. No layout, issuer or reserve is configured. Never
//! use a Burn as a vote, an unkeyed read as evidence, or a scaled balance
//! as the result.
use super::{
    eth, paired, preimage, read_of, topic, topic_address, value, word, Addr, Base, Flows, Names, Read, Reads, Tally, Word, Write, CALL, DELEGATE, STATIC,
    TRANSFER, ZERO,
};
use std::collections::BTreeMap;
use substreams::scalar::BigInt;

/// Burn(address indexed from, address indexed target, uint256 value, uint256 balanceIncrease, uint256 index)
const BURN: Word = topic("4cf25bc1d991c17529c25213d3cc0cda295eeaad5f13f361969b12ea48015f90");
const BURN_CALL: [u8; 4] = [0xd7, 0x02, 0x0d, 0x0a]; // burn(address,address,uint256,uint256)
const INCOME: [u8; 4] = [0xd1, 0x5e, 0x00, 0x53]; // getReserveNormalizedIncome(address)
const RAY: u128 = 10u128.pow(27);

/// Multiply before dividing, even when the product needs all 256 bits.
fn underlying(shares: &[u8], index: &[u8]) -> BigInt {
    BigInt::from_unsigned_bytes_be(shares) * BigInt::from_unsigned_bytes_be(index) / BigInt::from_unsigned_bytes_be(&RAY.to_be_bytes())
}

fn child(parent: &eth::Call, call: &eth::Call) -> bool {
    call.parent_index == parent.index
        && parent.begin_ordinal < call.begin_ordinal
        && call.begin_ordinal < call.end_ordinal
        && call.end_ordinal < parent.end_ordinal
        && call.caller == parent.address
}

fn success(call: &eth::Call) -> bool {
    call.executed_code && !call.status_failed && !call.status_reverted && !call.state_reverted && !call.suicide && value(call) == Some([0; 32])
}

fn forwards(proxy: &eth::Call, implementation: &eth::Call) -> bool {
    child(proxy, implementation)
        && implementation.call_type == DELEGATE
        && implementation.input == proxy.input
        && implementation.return_data == proxy.return_data
        && success(proxy)
        && success(implementation)
}

/// Calls are in execution order. Look up one complete subtree, with no
/// per-token scan of the transaction.
fn subtree<'a>(tx: &'a eth::TransactionTrace, token: &Addr, read: &Read, scaled: bool) -> Option<&'a [eth::Call]> {
    let at = tx.calls.binary_search_by_key(&read.begin.0, |c| c.begin_ordinal).ok()?;
    let calls = &tx.calls[at..];
    let root = &calls[0];
    if root.call_type != STATIC
        || root.address[..] != *token
        || root.input.len() != 36
        || read_of(root) != Some((read.holder, true, scaled))
        || root.return_data[..] != read.value
        || (root.end_ordinal, 0, 0) != read.end
    {
        return None;
    }
    Some(&calls[..calls.partition_point(|c| c.begin_ordinal < root.end_ordinal)])
}

/// The only accepted external read is the burn pool's normalized income
/// for the very asset paid to the holder, at the same index as the burn.
fn confirmed(tx: &eth::TransactionTrace, burn: &eth::Call, token: &Addr, holder: &Addr, base: &Base, reads: &Reads, shares: &Word) -> Option<()> {
    let [read] = reads.balance.as_slice() else { return None };
    if !read.persisted || read.holder != *holder || read.value != [0; 32] || !read.external || read.keys.len() != 1 || !read.bases.contains(base) {
        return None;
    }
    let [balance, implementation, income, provider] = subtree(tx, token, read, false)? else {
        return None;
    };
    let proxy = tx.calls.get(tx.calls.binary_search_by_key(&burn.parent_index, |c| c.index).ok()?)?;
    if proxy.address[..] != *token
        || proxy.call_type != CALL
        || !forwards(proxy, burn)
        || balance.caller[..] != *holder
        || balance.begin_ordinal <= proxy.end_ordinal
        || !forwards(balance, implementation)
        || implementation.address != burn.address
        || income.parent_index != implementation.index
        || income.caller[..] != *token
        || income.begin_ordinal <= implementation.begin_ordinal
        || income.end_ordinal >= implementation.end_ordinal
        || income.call_type != STATIC
        || income.address != proxy.caller
        || !forwards(income, provider)
        || income.input.len() != 36
        || income.input[..4] != INCOME
        || income.return_data[..] != burn.input[100..]
    {
        return None;
    }
    let reserve = topic_address(&income.input[4..])?;
    let payout = tx.calls.get(tx.calls.partition_point(|c| c.begin_ordinal <= burn.logs[1].ordinal))?;
    if reserve == ZERO
        || reserve == *token
        || payout.parent_index != burn.index
        || payout.caller[..] != *token
        || payout.address[..] != reserve
        || payout.begin_ordinal <= burn.logs[1].ordinal
        || payout.begin_ordinal >= payout.end_ordinal
        || payout.end_ordinal >= burn.end_ordinal
        || payout.call_type != CALL
        || !success(payout)
        || payout.input.len() != 68
        || payout.input[..4] != paired::TRANSFER_CALL
        || payout.input[4..] != burn.input[36..100]
        || payout.return_data[..] != word(&[1])?
    {
        return None;
    }
    let (mut before, mut after) = (false, false);
    for r in &reads.scaled {
        if !r.persisted || r.holder != *holder || !r.pure(base) {
            return None;
        }
        let [outer, inner] = subtree(tx, token, r, true)? else { return None };
        if outer.caller != proxy.caller || !forwards(outer, inner) || inner.address != burn.address {
            return None;
        }
        if r.end.0 < proxy.begin_ordinal && r.value == *shares {
            before = true;
        } else if r.begin.0 > proxy.end_ordinal && r.end < read.begin && r.value == [0; 32] {
            after = true;
        } else {
            return None;
        }
    }
    (before && after).then_some(())
}

/// Only one non-exact holder and one frame for the entire token. The index
/// advances, the supply falls by all the holder's shares, then the same
/// keyed word clears its low half, keeping that index.
pub(super) fn balances(
    tx: &eth::TransactionTrace,
    token: &Addr,
    tallies: &BTreeMap<Base, Tally>,
    writes: &[Write],
    reads: &Reads,
    names: &Names,
    flows: &Flows,
) -> Option<BTreeMap<Addr, Word>> {
    let [advance, supply, clear] = writes else { return None };
    let (base, t) = tallies.first_key_value()?;
    let frame = advance.frame;
    if tallies.len() != 1
        || base.vyper
        || base.solady
        || t.nested
        || t.exact != 0
        || t.dust != 0
        || t.mismatch != 1
        || names.named.len() != 2
        || !names.admin.is_empty()
        || !names.flags.is_empty()
        || names.unmatched_sender
        || clear.frame != frame
        || supply.frame != frame
        || advance.key != clear.key
        || supply.key == clear.key
        || supply.key[..24] != [0; 24]
        || advance.new != clear.old
        || advance.old[16..] != advance.new[16..]
        || clear.new[..16] != advance.new[..16]
        || clear.new[16..] != [0; 16]
        || advance.old[..16] < RAY.to_be_bytes()[..]
        || advance.old[..16] >= advance.new[..16]
    {
        return None;
    }
    let (call, _) = flows.get(&(frame, *token))?;
    let [transfer, burn] = call.logs.as_slice() else { return None };
    let [event, from, to] = transfer.topics.as_slice() else { return None };
    let [sig, owner, receiver] = burn.topics.as_slice() else { return None };
    let holder = topic_address(from)?;
    let shares = word(&advance.old[16..])?;
    let ordinals = [
        call.begin_ordinal,
        advance.seq.0,
        supply.seq.0,
        clear.seq.0,
        transfer.ordinal,
        burn.ordinal,
        call.end_ordinal,
    ];
    if call.storage_changes.len() != 3
        || !ordinals.windows(2).all(|p| p[0] < p[1])
        || preimage(call, &advance.key)? != (holder, base.slot)
        || paired::delta(&supply.old, &supply.new) != paired::delta(&shares, &[0; 32])
        || holder == ZERO
        || holder == *token
        || shares == [0; 32]
        || transfer.address[..] != *token
        || event[..] != TRANSFER
        || topic_address(to)? != ZERO
        || transfer.data.len() != 32
        || burn.address[..] != *token
        || sig[..] != BURN
        || owner != from
        || receiver != from
        || burn.data.len() != 96
        || burn.data[..32] != transfer.data
        || burn.data[64..] != word(&advance.new[..16])?
        || call.input.len() != 132
        || call.input[..4] != BURN_CALL
        || call.input[4..36] != from[..]
        || call.input[36..68] != from[..]
        || call.input[100..] != burn.data[64..]
        || !call.return_data.is_empty()
    {
        return None;
    }
    let old = underlying(&shares, &advance.old[..16]);
    let new = underlying(&shares, &advance.new[..16]);
    if old != BigInt::from_unsigned_bytes_be(&transfer.data)
        || new != BigInt::from_unsigned_bytes_be(&call.input[68..100])
        || new - old != BigInt::from_unsigned_bytes_be(&burn.data[32..64])
    {
        return None;
    }
    confirmed(tx, call, token, &holder, base, reads, &shares)?;
    Some(BTreeMap::from([(holder, [0; 32])]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn withdrawals() -> impl Iterator<Item = (eth::Block, usize)> {
        [
            (&include_bytes!("../../tests/fixtures/v078/base-69216115-supply.pb")[..], 69),
            (&include_bytes!("../../tests/fixtures/v078/base-69216118-supply.pb")[..], 74),
        ]
        .into_iter()
        .map(|(bytes, burn)| (crate::decode_block(bytes).unwrap(), burn))
    }

    fn rows(block: &eth::Block, token: &[u8]) -> Vec<(Vec<u8>, String)> {
        crate::run(block)
            .unwrap()
            .balances
            .into_iter()
            .filter(|r| r.contract.as_deref() == Some(token))
            .map(|r| (r.address, r.amount))
            .collect()
    }

    #[test]
    fn closes_only_the_supply_side_with_and_without_accrual() {
        for (block, i) in withdrawals() {
            let calls = &block.transaction_traces[0].calls;
            let burn = &calls[i];
            assert_eq!(rows(&block, &burn.caller), vec![(burn.input[16..36].to_owned(), "0".to_string())]);
            let debt = calls
                .iter()
                .find(|c| c.call_type == CALL && c.input.starts_with(&[0xf5, 0x29, 0x8a, 0xca]))
                .unwrap();
            assert!(rows(&block, &debt.address).is_empty());
        }
    }

    #[test]
    fn scales_by_floor_without_intermediate_overflow() {
        let index = (2 * RAY - 1).to_be_bytes();
        assert_eq!(underlying(&[2], &index), BigInt::from(3));
        let units = BigInt::from_unsigned_bytes_be(&u128::MAX.to_be_bytes());
        assert_eq!(underlying(&u128::MAX.to_be_bytes(), &(RAY * 2).to_be_bytes()), &units + &units);
    }

    fn reject(edits: &[fn(&mut [eth::Call], usize)]) {
        for (block, i) in withdrawals() {
            let token = &block.transaction_traces[0].calls[i].caller;
            for (n, edit) in edits.iter().enumerate() {
                let mut changed = block.clone();
                edit(&mut changed.transaction_traces[0].calls, i);
                assert!(rows(&changed, token).is_empty(), "block {} mutation {n}", block.number);
            }
        }
    }

    #[test]
    fn requires_the_whole_indexed_burn_and_payout() {
        reject(&[
            |c, i| c[i].keccak_preimages.clear(),
            |c, i| c[i].storage_changes[2].new_value[31] ^= 1,
            |c, i| c[i].storage_changes[2].old_value[15] ^= 1,
            |c, i| c[i].storage_changes[1].new_value[31] ^= 1,
            |c, i| c[i].storage_changes[0].old_value[8] ^= 1,
            |c, i| c[i].logs[1].topics[2][31] ^= 1,
            |c, i| c[i].logs[1].data[95] ^= 1,
            |c, i| c[i].logs[1].data[63] ^= 1,
            |c, i| c[i].logs[0].ordinal = c[i].logs[1].ordinal,
            |c, i| c[i].logs[0].topics[2][31] ^= 1,
            |c, i| c[i].input.truncate(4),
            |c, i| {
                let mut extra = c[i].storage_changes[2].clone();
                extra.ordinal += 1;
                extra.old_value.clone_from(&extra.new_value);
                extra.new_value[31] = 1;
                c[i].storage_changes.push(extra);
            },
            |c, i| c[i + 3].input[67] ^= 1, // underlying payout
            |c, i| c[i + 3].address[19] ^= 1,
        ]);
    }

    #[test]
    fn rejects_missing_and_conflicting_confirmations() {
        // Closing scaled read at i+5, then balanceOf at i+9 and
        // normalized income at i+11, each forwarded to its implementation.
        reject(&[
            |c, i| {
                c[i - 6].return_data[31] ^= 1; // conflicting opening shares
                c[i - 5].return_data[31] ^= 1;
            },
            |c, i| c[i + 5].return_data[31] ^= 1,
            |c, i| c[i + 6].keccak_preimages.clear(),
            |c, i| c[i + 7].address = c[i + 9].address.clone(), // a second, nonzero balanceOf
            |c, i| c[i + 9].input.truncate(4),
            |c, i| c[i + 9].status_failed = true,
            |c, i| c[i + 9].state_reverted = true,
            |c, i| c[i + 9].return_data[31] ^= 1,
            |c, i| c[i + 9].begin_ordinal = c[i].begin_ordinal,
            |c, i| c[i + 10].keccak_preimages.clear(),
            |c, i| c[i + 10].address[19] ^= 1,
            |c, i| c[i + 11].address[19] ^= 1,
            |c, i| c[i + 11].input[3] ^= 1,
            |c, i| {
                c[i + 11].return_data[31] ^= 1;
                c[i + 12].return_data[31] ^= 1;
            },
            |c, i| {
                c[i + 11].input[3] ^= 1;
                c[i + 12].input[3] ^= 1;
            },
        ]);
    }
}
