//! Fail closed on near misses of the paired shapes in the saved Extended transactions.
use buffa::Message;
use erc20_balances::run;
use substreams_ethereum::pb::eth::v2 as eth;

fn case(file: &str) -> (eth::Block, Vec<u8>, usize) {
    let cases: serde_json::Value = serde_json::from_str(include_str!("fixtures/v077/cases.json")).unwrap();
    let case = cases["cases"].as_array().unwrap().iter().find(|c| c["file"] == file).unwrap();
    let token = hex::decode(&case["token"].as_str().unwrap()[2..]).unwrap();
    let bytes = std::fs::read(format!("{}/tests/fixtures/v077/{file}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let block = eth::Block::decode_from_slice(&bytes).unwrap();
    let frame = block.transaction_traces[0]
        .calls
        .iter()
        .position(|c| c.storage_changes.iter().any(|w| w.address == token))
        .unwrap();
    assert_eq!(count(&block, &token), 2);
    (block, token, frame)
}

fn count(block: &eth::Block, token: &[u8]) -> usize {
    run(block).unwrap().balances.iter().filter(|row| row.contract.as_deref() == Some(token)).count()
}

fn rejects(file: &str, edits: &[fn(&mut eth::Call)]) {
    let (b, token, i) = case(file);
    for (index, edit) in edits.iter().enumerate() {
        let mut changed = b.clone();
        edit(&mut changed.transaction_traces[0].calls[i]);
        assert_eq!(count(&changed, &token), 0, "{file} mutation {index}");
    }
}

#[test]
fn paired_transfers_reject_ambiguous_frames() {
    for file in [
        "eth-26610415-checkpoint-transfer-from.pb",
        "eth-26610421-ldo-checkpoints.pb",
        "eth-26610418-packed-high.pb",
        "eth-26617605-packed-low.pb",
        "base-69216117-b20.pb",
    ] {
        rejects(
            file,
            &[
                |c| c.input.push(0),
                |c| *c.input.last_mut().unwrap() ^= 1,
                |c| c.return_data.fill(0),
                |c| {
                    let mut extra = c.storage_changes.last().unwrap().clone();
                    extra.key.fill(0x11);
                    extra.ordinal += 1;
                    c.storage_changes.push(extra);
                },
            ],
        );
    }
}

#[test]
fn b20_requires_precompile_execution_both_holder_keys_and_exact_deltas() {
    rejects(
        "base-69216117-b20.pb",
        &[
            |c| c.executed_code = true,
            |c| {
                c.keccak_preimages.insert("unexpected".into(), "preimage".into());
            },
            |c| c.storage_changes[0].key[0] ^= 1,
            |c| c.storage_changes[1].old_value[0] ^= 1,
            |c| c.caller[0] ^= 1,
        ],
    );
}

#[test]
fn checkpoints_require_lengths_array_preimages_heights_and_verified_allowances() {
    rejects(
        "eth-26610421-ldo-checkpoints.pb",
        &[
            |c| c.storage_changes[0].old_value[31] ^= 1,
            |c| c.storage_changes[1].key[31] ^= 1,
            |c| c.storage_changes[1].new_value[31] ^= 1,
            |c| c.storage_changes[3].new_value[15] ^= 1,
            |c| {
                c.keccak_preimages.retain(|_, v| v.len() != 64);
            },
        ],
    );
    rejects(
        "eth-26610415-checkpoint-transfer-from.pb",
        &[
            |c| c.storage_changes[0].new_value[31] ^= 1,
            |c| c.caller[0] ^= 1,
            |c| {
                c.keccak_preimages.remove(&hex::encode(&c.storage_changes[0].key));
            },
        ],
    );
}

#[test]
fn missing_or_contradictory_reads_cannot_establish_balances() {
    for file in [
        "eth-26610415-checkpoint-transfer-from.pb",
        "eth-26610421-ldo-checkpoints.pb",
        "eth-26610418-packed-high.pb",
        "eth-26617605-packed-low.pb",
    ] {
        let (b, token, i) = case(file);
        let writes = &b.transaction_traces[0].calls[i].storage_changes;
        for broken in [true, false] {
            let mut changed = b.clone();
            let mut changed_reads = 0;
            for call in &mut changed.transaction_traces[0].calls {
                if call.address == token
                    && call.input.starts_with(&[0x70, 0xa0, 0x82, 0x31])
                    && (if file.contains("packed") {
                        call.begin_ordinal > writes.last().unwrap().ordinal
                    } else {
                        call.end_ordinal < writes[writes.len() - 4].ordinal
                    })
                {
                    if broken {
                        call.return_data[31] ^= 1;
                    } else {
                        call.input[0] ^= 1;
                    }
                    changed_reads += 1;
                }
            }
            assert!(changed_reads >= 2);
            assert_eq!(count(&changed, &token), 0, "{file}");
        }
    }
}
