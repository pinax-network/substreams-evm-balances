//! Corrupt one piece of evidence in a real transferFrom. The result must
//! be a refusal, never a partial collection of balances.
mod common;
use aave_governance_balances::{parse, project};
use buffa::Message;
use serde_json::{json, Value};
use substreams_ethereum::pb::eth::v2::{Block, Call, CodeChange, TransactionTraceStatus};

const SAMPLE: &str = include_str!("../mainnet-sample.json");
const DISABLED: &str = r#"{"chain_id":1,"windows":[]}"#;

fn single() -> Block {
    common::as_short_block(
        Block::decode_from_slice(include_bytes!("../../../erc20/balances/tests/fixtures/v078/eth-26617605-delegation.pb").as_slice()).unwrap(),
    )
}

fn frame(b: &mut Block) -> &mut Call {
    b.transaction_traces[0].calls.iter_mut().find(|c| c.index == 4).unwrap()
}

fn reject(edit: impl FnOnce(&mut Block)) {
    let mut block = single();
    edit(&mut block);
    assert!(project(&block, &parse(SAMPLE).unwrap()).is_err());
}

#[test]
fn windows_are_explicit_and_cannot_be_reinterpreted() {
    let sample: Value = serde_json::from_str(SAMPLE).unwrap();
    let first = &sample["windows"][0];
    let second = &sample["windows"][1];
    for params in [
        json!({"chain_id":56,"windows":[first]}),
        json!({"chain_id":1,"windows":[first,first]}),
        json!({"chain_id":1,"windows":[second,first]}),
        json!({"chain_id":1,"windows":[first],"balance_bits":112}),
        json!({"chain_id":1,"windows":[{"first_block":1,"parent_hash":first["parent_hash"],"block_hashes":[]}]}),
        json!({"chain_id":1,"windows":[{"first_block":1,"parent_hash":first["parent_hash"],"block_hashes":["0x00"]}]}),
        json!({"chain_id":1,"windows":[{"first_block":u64::MAX,"parent_hash":first["parent_hash"],"block_hashes":first["block_hashes"]}]}),
    ] {
        assert!(parse(&params.to_string()).is_err(), "{params}");
    }
    let mut block = single();
    assert!(project(&block, &parse(DISABLED).unwrap()).unwrap().balances.is_empty());
    for n in [26_610_414, 26_610_422, 26_617_600, 26_617_610] {
        block.number = n;
        assert!(project(&block, &parse(SAMPLE).unwrap()).unwrap().balances.is_empty());
    }
    reject(|b| b.hash[0] ^= 1);
    reject(|b| b.header.as_option_mut().unwrap().hash[0] ^= 1);
    reject(|b| b.header.as_option_mut().unwrap().parent_hash[0] ^= 1);
    reject(|b| b.header.as_option_mut().unwrap().number += 1);
    reject(|b| b.ver = 4);
    reject(|b| b.detail_level = 1.into());
    reject(|b| b.transaction_traces[0].calls.clear());
    reject(|b| b.transaction_traces.clear());
    reject(|b| b.transaction_traces[0].status = 0.into());
    reject(|b| b.transaction_traces[0].index = 1);
    reject(|b| b.transaction_traces[0].receipt.as_option_mut().unwrap().cumulative_gas_used -= 1);
}

#[test]
fn even_transient_binding_changes_invalidate_the_block() {
    let pointer = hex::decode("360894a13ba1a3210667c828492db98dca3e2076cc3735a920a3ca505d382bbc").unwrap();
    for noop in [true, false] {
        let mut b = single();
        let c = frame(&mut b);
        let mut first = c.storage_changes[0].clone();
        first.key = pointer.clone();
        first.old_value = [vec![0; 12], c.address.clone()].concat();
        first.new_value = first.old_value.clone();
        if !noop {
            first.new_value[31] ^= 1;
        }
        let mut restore = first.clone();
        restore.old_value = first.new_value.clone();
        restore.new_value = first.old_value.clone();
        restore.ordinal += 1;
        c.storage_changes.extend([first, restore]);
        let err = project(&b, &parse(SAMPLE).unwrap()).unwrap_err();
        assert!(err.to_string().contains("binding invalidated"));
    }
    for implementation in [true, false] {
        let mut b = single();
        let call = frame(&mut b);
        let address = if implementation { call.address.clone() } else { call.caller.clone() };
        let change = CodeChange {
            address,
            old_hash: vec![1; 32],
            new_hash: vec![2; 32],
            ..Default::default()
        };
        reject(|b| b.code_changes.push(change.clone()));
        reject(|b| frame(b).code_changes.push(change.clone()));
    }
    reject(|b| {
        let call = frame(b).clone();
        b.system_calls.push(call);
    });
    reject(|b| frame(b).address[0] ^= 1);
    reject(|b| frame(b).caller[0] ^= 1);
    reject(|b| frame(b).parent_index += 1);
    reject(|b| frame(b).executed_code = false);
    reject(|b| frame(b).address_delegates_to = Some(vec![1; 20]));
    reject(|b| b.transaction_traces[0].calls.iter_mut().find(|c| c.index == 3).unwrap().address_delegates_to = Some(vec![1; 20]));
    reject(|b| frame(b).suicide = true);
    reject(|b| frame(b).status_failed = true);
}

#[test]
fn only_persisted_effects_can_emit() {
    let config = parse(SAMPLE).unwrap();
    let mut b = single();
    b.transaction_traces[0].status = TransactionTraceStatus::Reverted.into();
    assert!(project(&b, &config).is_err()); // A reverted transaction cannot persist receipt events.
    b.transaction_traces[0].receipt.as_option_mut().unwrap().logs.clear();
    assert!(project(&b, &config).unwrap().balances.is_empty());
    let mut b = single();
    for c in &mut b.transaction_traces[0].calls {
        c.state_reverted = true;
    }
    assert!(project(&b, &config).is_err()); // The receipt still records the transfers.
    b.transaction_traces[0].receipt.as_option_mut().unwrap().logs.clear();
    assert!(project(&b, &config).unwrap().balances.is_empty());
}

#[test]
fn receipts_detect_removed_and_corrupted_events() {
    reject(|b| b.transaction_traces[0].receipt.as_option_mut().unwrap().logs.clear());
    reject(|b| {
        let token = frame(b).caller.clone();
        let receipt = b.transaction_traces[0].receipt.as_option_mut().unwrap();
        receipt.logs.iter_mut().find(|l| l.address == token).unwrap().data[0] ^= 1;
    });
    reject(|b| b.transaction_traces[0].calls.truncate(2));
}

#[test]
fn balance_reads_can_veto_but_never_supply_an_observation() {
    let mut b = single();
    let config = parse(SAMPLE).unwrap();
    let expected = project(&b, &config).unwrap();
    let c = frame(&mut b);
    let mut input = vec![0x70, 0xa0, 0x82, 0x31];
    input.extend_from_slice(&c.input[4..36]);
    let mut value = c.storage_changes[1].new_value.clone();
    value[..19].fill(0);
    let tx = &mut b.transaction_traces[0];
    let start = tx.end_ordinal;
    let mut read = tx.calls[2..4].to_vec();
    for (i, call) in read.iter_mut().enumerate() {
        call.input = input.clone();
        call.return_data = value.clone();
        call.logs.clear();
        call.storage_changes.clear();
        call.index += 2;
        call.begin_ordinal = start + 1 + i as u64;
        call.end_ordinal = start + 4 - i as u64;
    }
    read[1].parent_index = read[0].index;
    tx.calls.extend(read);
    tx.end_ordinal += 5;
    assert_eq!(project(&b, &config).unwrap(), expected);
    for c in &mut b.transaction_traces[0].calls[4..] {
        c.return_data[31] ^= 1;
    }
    assert!(project(&b, &config).unwrap_err().to_string().contains("contradictory"));
    for c in &mut b.transaction_traces[0].calls[4..] {
        c.input[35] ^= 1;
    }
    assert_eq!(project(&b, &config).unwrap(), expected);
}

#[test]
fn both_balance_preimages_and_both_allowance_preimages_must_match() {
    let mut b = single();
    let keys: Vec<_> = frame(&mut b).keccak_preimages.keys().cloned().collect();
    assert_eq!(keys.len(), 4);
    for key in keys {
        reject(|b| {
            frame(b).keccak_preimages.remove(&key);
        });
        reject(|b| {
            frame(b).keccak_preimages.insert(key, "00".repeat(64));
        });
    }
    for i in 0..3 {
        reject(|b| frame(b).storage_changes[i].address[0] ^= 1);
        reject(|b| frame(b).storage_changes[i].key[0] ^= 1);
        reject(|b| frame(b).storage_changes[i].old_value[31] ^= 1);
        reject(|b| frame(b).storage_changes[i].new_value[31] ^= 1);
        reject(|b| frame(b).storage_changes[i].new_value.truncate(31));
    }
    reject(|b| frame(b).storage_changes[1].new_value[18] ^= 1);
    reject(|b| frame(b).storage_changes.swap(1, 2));
    reject(|b| {
        let c = frame(b);
        c.storage_changes.push(c.storage_changes[1].clone());
    });
    // Even a valid looking write hidden in an unrelated frame must be counted.
    reject(|b| {
        let change = frame(b).storage_changes[1].clone();
        b.transaction_traces[0].calls[0].storage_changes.push(change);
    });
}

#[test]
fn call_logs_and_calldata_must_agree_with_storage() {
    for i in 0..2 {
        reject(|b| frame(b).logs[i].topics[0][0] ^= 1);
        reject(|b| frame(b).logs[i].topics[1][0] ^= 1);
        reject(|b| frame(b).logs[i].topics[2][31] ^= 1);
        reject(|b| frame(b).logs[i].data[31] ^= 1);
        reject(|b| frame(b).logs[i].ordinal = 0);
    }
    reject(|b| frame(b).input.truncate(99));
    reject(|b| frame(b).return_data.clear());
    // Change forwarded calldata on both sides of the proxy boundary.
    for i in [0, 4, 35, 67, 99] {
        reject(|b| {
            for c in &mut b.transaction_traces[0].calls {
                if matches!(c.index, 3 | 4) {
                    c.input[i] ^= 1;
                }
            }
        });
    }
}

#[test]
fn generated_decoders_still_require_canonical_abi_words() {
    // Matching proxy and implementation bytes are insufficient. A decoder
    // can read the correct address or amount while ignoring malformed bytes.
    for edit in [
        (|c: &mut Call| c.input.push(0)) as fn(&mut Call),
        |c| c.input[4] = 1,
        |c| c.input[36] = 1,
        |c| c.input.truncate(99),
        |c| c.return_data.push(0),
        |c| c.return_data[31] = 2,
        |c| c.return_data[0] = 1,
    ] {
        reject(|b| {
            for c in &mut b.transaction_traces[0].calls[2..4] {
                edit(c);
            }
        });
    }
    // Mutate the receipt as well so the ABI guards alone must catch this.
    for i in 0..2 {
        let mut block = single();
        let log = &mut frame(&mut block).logs[i];
        log.topics[1][0] = 1;
        let corrupt = log.clone();
        let receipt = block.transaction_traces[0].receipt.as_option_mut().unwrap();
        let matching = receipt.logs.iter_mut().find(|l| l.ordinal == corrupt.ordinal).unwrap();
        *matching = corrupt;
        assert!(project(&block, &parse(SAMPLE).unwrap()).unwrap_err().to_string().contains("invalid AAVE event"));
    }
}

#[test]
fn a_packed_holder_can_close_at_zero() {
    let mut b = single();
    let c = frame(&mut b);
    let spent = c.logs[1].data.clone();
    let debit = &mut c.storage_changes[1];
    debit.old_value[19..].copy_from_slice(&spent[19..]);
    debit.new_value[19..].fill(0);
    assert_ne!(debit.new_value, vec![0; 32]);
    let holder = c.input[16..36].to_vec();
    let rows = project(&b, &parse(SAMPLE).unwrap()).unwrap().balances;
    assert_eq!(rows.iter().find(|row| row.address == holder).unwrap().amount, "0");
}

#[test]
fn continuity_includes_the_high_bits_across_two_transfers() {
    let mut b = Block::decode_from_slice(include_bytes!("fixtures/eth-26610419-delegation.pb").as_slice()).unwrap();
    let last = b.transaction_traces.iter_mut().find(|tx| tx.index == 169).unwrap();
    let c = last.calls.iter_mut().find(|c| c.index == 4).unwrap();
    // The signed delta and both low 104-bit balances still match.
    c.storage_changes[1].old_value[18] ^= 1;
    c.storage_changes[1].new_value[18] ^= 1;
    let err = project(&common::as_short_block(b), &parse(SAMPLE).unwrap()).unwrap_err();
    assert!(err.to_string().contains("discontinuous"));
}

#[test]
fn dropping_the_last_debit_cannot_turn_an_intermediate_value_into_a_close() {
    let original = Block::decode_from_slice(include_bytes!("fixtures/eth-26610419-delegation.pb").as_slice()).unwrap();
    let mut block = common::as_short_block(original);
    let config = parse(SAMPLE).unwrap();
    assert!(project(&block, &config).is_ok());
    block.transaction_traces.pop();
    assert!(project(&block, &config).unwrap_err().to_string().contains("missing transaction traces"));
}

#[test]
fn a_reverted_status_cannot_hide_the_final_debit_in_the_receipt() {
    let original = Block::decode_from_slice(include_bytes!("fixtures/eth-26610419-delegation.pb").as_slice()).unwrap();
    let mut block = common::as_short_block(original);
    let config = parse(SAMPLE).unwrap();
    assert!(project(&block, &config).is_ok());
    block.transaction_traces.last_mut().unwrap().status = TransactionTraceStatus::Reverted.into();
    assert!(project(&block, &config).unwrap_err().to_string().contains("failed transaction receipt"));
}
