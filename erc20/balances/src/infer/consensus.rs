//! One dividend-tracker mint where two mappings tie. Verify the absolute
//! setBalance argument, both stored intervals and the supply change. Never
//! select either mapping for another holder, frame or contract.
use super::{
    divides, eth, paired::delta, preimage, thousandfold, topic, topic_address, value, word, Addr, Base, Flows, Names, Reads, Tally, Word, Write, CALL,
    TRANSFER, ZERO,
};
use std::collections::{BTreeMap, BTreeSet};

const SET_BALANCE: [u8; 4] = [0xe3, 0x04, 0x43, 0xbc]; // setBalance(address,uint256)
const PROCESS: [u8; 4] = [0xff, 0xb2, 0xc4, 0x79]; // process(uint256)

// DividendWithdrawn(address,uint256) and Claim(address,uint256,bool).
const WITHDRAWN: Word = topic("ee503bee2bb6a87e57bc57db795f98137327401a0e7b7ce42e37926cc1a9ca4d");
const CLAIM: Word = topic("a2c38e2d2fb7e3e1912d937fd1ca11ed6d51864dee4cfa7a7bf02becd7acf092");

/// A claim moves two auxiliary words. Match the holder, amount, automatic
/// flag and order of both logs to distinguish these words from another base.
fn claim(call: &eth::Call, ws: &[Write], logs: &[eth::Log]) -> Option<(Addr, Word, Word)> {
    let [paid, time] = ws else { return None };
    let [withdrawal, claim] = logs else { return None };
    let [event, who] = withdrawal.topics.as_slice() else { return None };
    let [claimed, account, automatic] = claim.topics.as_slice() else {
        return None;
    };
    let holder = topic_address(who)?;
    let amount = Word::try_from(withdrawal.data.as_slice()).ok()?;
    let (recipient, dividends) = preimage(call, &paid.key)?;
    let (owner, clock) = preimage(call, &time.key)?;
    (event[..] == WITHDRAWN
        && claimed[..] == CLAIM
        && holder != ZERO
        && holder == recipient
        && holder == owner
        && account == who
        && automatic[..] == word(&[1])?
        && withdrawal.address == call.address
        && claim.address == call.address
        && paid.old < paid.new
        && delta(&paid.old, &paid.new) == delta(&[0; 32], &amount)
        && claim.data == withdrawal.data
        && time.new[..24] == [0; 24]
        && time.old < time.new
        && paid.seq.0 < withdrawal.ordinal
        && withdrawal.ordinal < time.seq.0
        && time.seq.0 < claim.ordinal
        && claim.ordinal < call.end_ordinal)
        .then_some((holder, dividends, clock))
}

/// All token writes after the mint must be independent claims of other
/// holders and one cursor advance, in a subsequent process call.
fn batch(tx: &eth::TransactionTrace, set: &eth::Call, tail: &[Write], owner: (Addr, Word, Word), time: Word) -> Option<()> {
    let (cursor, claims) = tail.split_last()?;
    let process = &tx.calls[tx.calls.binary_search_by_key(&cursor.frame.2, |c| c.index).ok()?];
    let (pairs, []) = claims.as_chunks::<2>() else { return None };
    let count = pairs.len();
    if count == 0
        || process.logs.len() != claims.len()
        || process.begin_ordinal <= set.end_ordinal
        || process.caller != set.caller
        || process.parent_index != set.parent_index
        || process.input.len() != 36
        || process.input[..4] != PROCESS
        || process.return_data.len() != 96
        || process.return_data[..32] != word(&count.to_be_bytes())?
        || process.return_data[32..64] != process.return_data[..32]
        || process.return_data[64..] != cursor.new
        || cursor.key[..24] != [0; 24]
        || delta(&cursor.old, &cursor.new) != delta(&[0; 32], &word(&count.to_be_bytes())?)
        || !direct(process, &set.address, tail)
    {
        return None;
    }
    let mut after = process.begin_ordinal;
    for (ws, logs) in pairs.iter().zip(process.logs.as_chunks::<2>().0) {
        let (holder, dividends, clock) = claim(process, ws, logs)?;
        if holder == owner.0 || dividends != owner.1 || clock != owner.2 || ws[1].new != time || ws[0].seq.0 <= after {
            return None;
        }
        after = logs[1].ordinal;
    }
    (after < cursor.seq.0).then_some(())
}

fn direct(call: &eth::Call, token: &[u8], ws: &[Write]) -> bool {
    call.address == token
        && call.call_type == CALL
        && call.executed_code
        && !call.status_failed
        && !call.status_reverted
        && !call.state_reverted
        && !call.suicide
        && call.caller.len() == 20
        && call.caller != token
        && call.caller[..] != ZERO
        && value(call) == Some([0; 32])
        && call.storage_changes.len() == ws.len()
        && ws
            .iter()
            .all(|w| w.frame.2 == call.index && call.begin_ordinal < w.seq.0 && w.seq.0 < call.end_ordinal)
}

pub(super) fn balances(
    tx: &eth::TransactionTrace,
    token: &Addr,
    tallies: &BTreeMap<Base, Tally>,
    ws: &[Write],
    reads: &Reads,
    names: &Names,
    flows: &Flows,
) -> Option<BTreeMap<Addr, Word>> {
    let [supply, credit, correction, mirror, _, time, tail @ ..] = ws else {
        return None;
    };
    let frame = credit.frame;
    let (call, net) = flows.get(&(frame, *token))?;
    if !reads.balance.is_empty()
        || !reads.scaled.is_empty()
        || !names.flags.is_empty()
        || !names.admin.is_empty()
        || names.unmatched_sender
        || names.named.len() != 2
        || call.input.len() != 68
        || call.input[..4] != SET_BALANCE
        || !call.return_data.is_empty()
        || !direct(call, token, &ws[..6])
        || tallies.len() != 5
        || tallies
            .iter()
            .any(|(b, t)| b.vyper || b.solady || t.nested || t.dust != 0 || t.exact + t.mismatch != 1)
        || tallies.values().filter(|t| t.exact == 1).count() != 2
        || ws.windows(2).any(|p| p[0].seq >= p[1].seq)
        || ws.iter().map(|w| w.key).collect::<BTreeSet<_>>().len() != ws.len()
    {
        return None;
    }
    let holder = topic_address(&call.input[4..36])?;
    let [mint, _, _] = call.logs.as_slice() else { return None };
    let [event, from, to] = mint.topics.as_slice() else { return None };
    if holder == ZERO
        || holder == *token
        || net.len() != 1
        || mint.address[..] != *token
        || event[..] != TRANSFER
        || topic_address(from)? != ZERO
        || to[..] != call.input[4..36]
        || mint.data.len() != 32
        || call.input[36..] != credit.new
        || credit.old == [0; 32]
        || credit.old >= credit.new
        || credit.new[..16] != [0; 16]
        || (credit.old, credit.new) != (mirror.old, mirror.new)
        || preimage(call, &credit.key)?.0 != holder
        || preimage(call, &mirror.key)?.0 != holder
        || preimage(call, &correction.key)?.0 != holder
        || supply.key[..24] != [0; 24]
        || supply.old < credit.old
        || supply.new[..16] != [0; 16]
        || credit.seq.0 >= mint.ordinal
        || mint.ordinal >= correction.seq.0
    {
        return None;
    }
    let amount = net.get(&holder)?;
    let corrected = delta(&correction.old, &correction.new);
    // The only other large movement is a negative dividend correction,
    // an integral multiple of the minted amount in the opposite direction.
    if delta(&credit.old, &credit.new) != *amount
        || delta(&supply.old, &supply.new) != *amount
        || correction.new >= correction.old
        || correction.new[0] & correction.old[0] & 0x80 == 0
        || !thousandfold(amount.abs(), corrected.abs())
        || !divides(amount.abs(), corrected.abs())
    {
        return None;
    }
    let owner = claim(call, &ws[4..6], &call.logs[1..])?;
    if owner.0 != holder {
        return None;
    }
    batch(tx, call, tail, owner, time.new)?;
    Some(BTreeMap::from([(holder, credit.new)]))
}
