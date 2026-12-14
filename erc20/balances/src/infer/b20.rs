//! Base B-20 asset precompile. Its native handlers record no Keccak
//! preimages. Test the protocol's ERC-7201 key derivation only against
//! exact paired writes. The usual read and continuity vetoes still apply.
use super::{
    eth,
    paired::{delta, transfer},
    topic, topic_address, value, word, Addr, Base, Frame, Names, Tally, Word, Write, CALL, SUCCEEDED,
};
use std::collections::BTreeMap;

// ERC-7201("base.b20") + 4 and + 5, respectively. Base's common
// core_storage.rs and b20_factory/variant.rs at 05c325d16ae9b51509ed8176aade6c443715b273.
const BALANCES: Base = solidity(topic("c78b71fee795ddd74aff64ea9b2474194c938c3196430e10bb5f01ed48434004"));
const ALLOWANCES: Base = solidity(topic("c78b71fee795ddd74aff64ea9b2474194c938c3196430e10bb5f01ed48434005"));
const APPROVAL: Word = topic("8c5be1e5ebec7d5bd14f71427d1e84f3dd0314c0f7b2291e5b200ac8c7c3b925");

const fn solidity(slot: Word) -> Base {
    Base {
        slot,
        vyper: false,
        solady: false,
    }
}

fn asset(token: &Addr) -> bool {
    token[0] == 0xb2 && token[1..11] == [0; 10]
}

fn allowance(owner: &Addr, spender: &Addr) -> Word {
    solidity(ALLOWANCES.key(owner)).key(spender)
}

fn approval(call: &eth::Call, w: &Write, caller: &Addr) -> Option<()> {
    let [log] = call.logs.as_slice() else { return None };
    let [topic, owner, spender] = log.topics.as_slice() else { return None };
    (topic[..] == APPROVAL
        && log.address == call.address
        && topic_address(owner)? == *caller
        && w.key == allowance(caller, &topic_address(spender)?)
        && log.data[..] == w.new
        && call.input.len() == 68
        && call.input[..4] == [0x09, 0x5e, 0xa7, 0xb3]
        && call.input[4..36] == spender[..]
        && call.input[36..] == w.new
        && call.return_data[..] == word(&[1])?
        && value(call)? == [0; 32])
        .then_some(())
}

/// Every persisted write of the token must belong to a verified transfer
/// or approval. In particular a transferFrom can debit an allowance by
/// exactly the same amount as the sender's balance.
fn tally(token: &Addr, writes: &[Write], calls: &BTreeMap<Frame, &eth::Call>, names: &Names) -> Option<Tally> {
    let mut exact = 0;
    for ws in writes.chunk_by(|a, b| a.frame == b.frame) {
        let call = *calls.get(&ws[0].frame)?;
        if call.address[..] != *token || call.storage_changes.len() != ws.len() || ws.windows(2).any(|p| p[0].seq >= p[1].seq) {
            return None;
        }
        let caller = Addr::try_from(call.caller.as_slice()).ok()?;
        if let [w] = ws {
            approval(call, w, &caller)?;
            continue;
        }
        let [debit, credit, rest @ ..] = ws else { return None };
        let event = transfer(token, call)?;
        let loss = delta(&event.amount, &[0; 32]);
        if debit.key != BALANCES.key(&event.from)
            || credit.key != BALANCES.key(&event.to)
            || delta(&debit.old, &debit.new) != loss
            || delta(&credit.old, &credit.new) != delta(&[0; 32], &event.amount)
        {
            return None;
        }
        match rest {
            [] => {}
            [w] if event.delegated && w.key == allowance(&event.from, &caller) && delta(&w.old, &w.new) == loss => {}
            _ => return None,
        }
        exact += 2;
    }
    (exact > 0 && names.named.len() == exact && names.admin.is_empty() && names.flags.is_empty()).then_some(Tally {
        exact: exact.try_into().ok()?,
        ..Default::default()
    })
}

pub(super) fn vote(block: &eth::Block, writes: &BTreeMap<Addr, Vec<Write>>, names: &super::Named, tallies: &mut BTreeMap<Addr, BTreeMap<Base, Tally>>) {
    if !tallies.keys().any(asset) {
        return;
    }
    let mut calls = BTreeMap::new();
    for tx in block.transaction_traces.iter().filter(|tx| tx.status == SUCCEEDED) {
        let mut parents = None;
        for c in &tx.calls {
            if c.call_type == CALL
                && !c.executed_code
                && !c.status_failed
                && !c.status_reverted
                && !c.state_reverted
                && c.keccak_preimages.is_empty()
                && !c.storage_changes.is_empty()
                && Addr::try_from(c.address.as_slice()).is_ok_and(|a| asset(&a))
            {
                let parents = parents.get_or_insert_with(|| {
                    tx.calls
                        .iter()
                        .filter(|c| c.depth > 0)
                        .map(|c| c.parent_index)
                        .collect::<std::collections::BTreeSet<_>>()
                });
                if !parents.contains(&c.index) {
                    calls.insert((false, tx.index, c.index), c);
                }
            }
        }
    }
    for (token, t) in tallies.iter_mut().filter(|(token, t)| t.is_empty() && asset(token)) {
        if let Some(votes) = names.get(token).and_then(|n| tally(token, &writes[token], &calls, n)) {
            t.insert(BALANCES, votes);
        }
    }
}
