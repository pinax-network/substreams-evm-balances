//! Two-sided transfers where whole-word voting could not find a balance.
//! Require one isolated pair of writes or appends and pure keyed reads.
//! Neither path generalizes a mask or a mapping to another holder.
use super::{
    after, eth, hash, packed, preimage, preimage32, topic_address, value, word, Addr, Base, Flows, Names, Net, Reads, Tally, Word, Write, CALL, DELEGATE,
    TRANSFER, ZERO,
};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const TRANSFER_CALL: [u8; 4] = [0xa9, 0x05, 0x9c, 0xbb];

pub(super) struct Transfer {
    pub from: Addr,
    pub to: Addr,
    pub amount: Word,
    pub delegated: bool,
}

/// Match the call, successful return and sole log, including the padded ABI arguments.
pub(super) fn transfer(token: &Addr, call: &eth::Call) -> Option<Transfer> {
    let [log] = call.logs.as_slice() else { return None };
    let [topic, sender, recipient] = log.topics.as_slice() else { return None };
    let from = topic_address(sender)?;
    let to = topic_address(recipient)?;
    let amount = Word::try_from(log.data.as_slice()).ok()?;
    if topic[..] != TRANSFER
        || log.address[..] != *token
        || from == ZERO
        || to == ZERO
        || from == to
        || amount == [0; 32]
        || call.status_failed
        || call.status_reverted
        || call.state_reverted
        || value(call)? != [0; 32]
        || call.return_data[..] != word(&[1])?
        || !(call.call_type == CALL && call.address[..] == *token || call.call_type == DELEGATE && call.caller[..] == *token)
    {
        return None;
    }
    let input = &call.input;
    let delegated = match (input.len(), input.get(..4)?) {
        (68, selector) if selector == TRANSFER_CALL && (call.call_type == DELEGATE || call.caller[..] == from) => false,
        (100, [0x23, 0xb8, 0x72, 0xdd]) if input[4..36] == sender[..] => true,
        _ => return None,
    };
    let args = &input[input.len() - 64..];
    (args[..32] == recipient[..] && args[32..] == amount).then_some(Transfer { from, to, amount, delegated })
}

pub(super) fn delta(old: &Word, new: &Word) -> Net {
    let mut net = Net::default();
    net.add(new);
    net.sub(old);
    net
}

/// MiniMe appends a checkpoint at keccak(length key) + old length.
/// The low half records this block, the high half the new balance.
fn append(call: &eth::Call, height: u64, length: &Write, entry: &Write) -> Option<Word> {
    let n = u64::from_be_bytes(length.old[24..].try_into().ok()?);
    let start = hash(&length.key);
    if length.old[..24] != [0; 24]
        || length.new != word(&n.checked_add(1)?.to_be_bytes())?
        || preimage32(call, &start)? != length.key
        || entry.key != after(&start, n)
        || entry.old != [0; 32]
        || entry.new[16..] != u128::from(height).to_be_bytes()
    {
        return None;
    }
    word(&entry.new[..16])
}

/// A transferFrom may first debit the caller's allowance under a nested mapping.
fn allowance(call: &eth::Call, w: &Write, from: &Addr, base: &Base, debit: &Net) -> bool {
    let Some((spender, inner)) = preimage(call, &w.key) else { return false };
    spender[..] == call.caller[..] && preimage(call, &inner).is_some_and(|(owner, slot)| owner == *from && slot != base.slot) && delta(&w.old, &w.new) == *debit
}

pub(super) fn balances(
    height: u64,
    token: &Addr,
    tallies: &BTreeMap<Base, Tally>,
    ws: &[Write],
    reads: &Reads,
    names: &Names,
    flows: &Flows,
) -> Option<BTreeMap<Addr, Word>> {
    // Never reconsider a direct vote, a tie or a contract rejected on a read.
    let mut bases = tallies.iter().filter(|(_, t)| !t.nested);
    let (base, t) = bases.next()?;
    if t.exact != 0
        || t.dust != 0
        || t.mismatch != 2
        || base.vyper
        || base.solady
        || bases.next().is_some()
        || !reads.scaled.is_empty()
        || reads.balance.len() < 2
        || names.named.len() != 2
        || names.unmatched_sender
        || !names.admin.is_empty()
        || !names.flags.is_empty()
        || !(2..=5).contains(&ws.len())
    {
        return None;
    }
    let frame = ws[0].frame;
    if ws.iter().any(|w| w.frame != frame) || ws.windows(2).any(|p| p[0].seq >= p[1].seq) || ws.iter().map(|w| w.key).collect::<BTreeSet<_>>().len() != ws.len()
    {
        return None;
    }
    let (call, net) = flows.get(&(frame, *token))?;
    let Transfer { from, to, amount, delegated } = transfer(token, call)?;
    if amount < word(&1_000_000u64.to_be_bytes())? || from == *token || to == *token || call.storage_changes.len() != ws.len() {
        return None;
    }
    let sides = [net.get(&from)?, net.get(&to)?];
    let data = match ws {
        [spent, tail @ ..] if delegated && ws.len() == 5 && call.call_type == CALL && allowance(call, spent, &from, base, sides[0]) => tail,
        _ if !delegated => ws,
        _ => return None,
    };
    let first = data.first()?;
    let last = data.last()?;
    let mut opening = [None; 2];
    let mut closing = [None; 2];
    for r in &reads.balance {
        if !r.persisted || !r.pure(base) || r.begin >= r.end || r.value[..16] != [0; 16] {
            return None;
        }
        let i = if r.holder == from {
            0
        } else if r.holder == to {
            1
        } else {
            return None;
        };
        let seen = if r.end < first.seq {
            &mut opening[i]
        } else if r.begin > last.seq {
            &mut closing[i]
        } else {
            return None;
        };
        if seen.replace(r.value).is_some_and(|v| v != r.value) {
            return None;
        }
    }
    let (a, b, values) = match data {
        [a, b] => {
            let values = [closing[0]?, closing[1]?];
            if !packed::matches([&a.old, &b.old], [&a.new, &b.new], values.each_ref(), sides) {
                return None;
            }
            (a, b, values)
        }
        [a, x, b, y] if call.call_type == CALL && opening.iter().all(Option::is_some) => (a, b, [append(call, height, a, x)?, append(call, height, b, y)?]),
        _ => return None,
    };
    for (i, (holder, w)) in [(from, a), (to, b)].into_iter().enumerate() {
        if preimage(call, &w.key)? != (holder, base.slot)
            || opening[i].is_some_and(|old| delta(&old, &values[i]) != *sides[i])
            || closing[i].is_some_and(|seen| seen != values[i])
        {
            return None;
        }
    }
    Some(BTreeMap::from([(from, values[0]), (to, values[1])]))
}
