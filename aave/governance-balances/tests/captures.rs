//! Historical AAVE transfers. The sender's two debits in 26,610,419 must
//! close once, even though each transfer also writes an allowance.
#![cfg(not(target_arch = "wasm32"))]

mod common;

use aave_governance_balances::{parse, project};
use buffa::{
    encoding::{skip_field, Tag, WireType},
    types::decode_bytes,
    Message,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use substreams_ethereum::pb::eth::v2::Block;

const CASES: &str = include_str!("fixtures/cases.json");
const AUDIT: &str = include_str!("../../../erc20/balances/tests/fixtures/v078/cases.json");
const ARCHIVE: &str = include_str!("../../../erc20/balances/tests/fixtures/v078/archive.csv");

fn prefixed(bytes: &[u8]) -> String {
    format!("0x{}", hex::encode(bytes))
}

// Hash the original transaction payloads. Re-encoding a decoded protobuf
// may reorder the Keccak preimage map and change the digest.
fn transaction_hashes(mut bytes: &[u8]) -> Vec<String> {
    let mut hashes = Vec::new();
    while !bytes.is_empty() {
        let tag = Tag::decode(&mut bytes).unwrap();
        if tag == Tag::new(10, WireType::LengthDelimited) {
            hashes.push(hex::encode(Sha256::digest(decode_bytes(&mut bytes).unwrap())));
        } else {
            skip_field(tag, &mut bytes).unwrap();
        }
    }
    hashes
}

fn capture(case: &Value, doc: &Value) -> Block {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(case["file"].as_str().unwrap());
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(hex::encode(Sha256::digest(&bytes)), case["fixture_sha256"]);
    let block = Block::decode_from_slice(&bytes).unwrap();
    assert_eq!(block.number, case["block"]);
    assert_eq!(prefixed(&block.hash), case["block_hash"]);
    assert_eq!(prefixed(&block.header.as_option().unwrap().parent_hash), case["parent_hash"]);
    let transactions = case["transactions"].as_array().unwrap();
    let hashes = transaction_hashes(&bytes);
    assert_eq!(hashes.len(), transactions.len());
    assert_eq!(block.transaction_traces.len(), transactions.len());
    for ((tx, digest), reference) in block.transaction_traces.iter().zip(hashes).zip(transactions) {
        assert_eq!(tx.index, reference["index"]);
        assert_eq!(prefixed(&tx.hash), reference["hash"]);
        assert_eq!(digest, reference["tx_sha256"]);
        assert!(tx
            .calls
            .iter()
            .any(|call| { prefixed(&call.caller) == doc["token"] && prefixed(&call.address) == doc["runtime"]["eip1967_implementation"] }));
    }
    block
}

#[test]
fn captures_match_the_recorded_mainnet_runtime_and_source_digests() {
    let doc: Value = serde_json::from_str(CASES).unwrap();
    let audit: Value = serde_json::from_str(AUDIT).unwrap();
    let metadata = audit["metadata"].as_array().unwrap().iter().find(|m| m["network"] == "eth").unwrap();
    assert_eq!(doc["network"], "eth");
    assert_eq!(doc["token"], metadata["token"]);
    for key in ["blocks", "runtime_sha256", "eip1967_implementation", "implementation_sha256"] {
        assert_eq!(doc["runtime"][key], metadata[key], "{key}");
    }

    // Pin the full payload digests from the original audit. Only the slice
    // and retained transaction digests can be recomputed from these files.
    let sources = [
        (26_610_419_u64, "efdc6a66b5a9aecc62bf893beb09bf85e7ebe71b6f728055f888b2f40a0e029d"),
        (26_617_605, "189308b64f3dd132076f7ebd9908a1353b2e56d00ba9bc3b24f0fbc7f08fce6a"),
        (26_617_607, "81ebccb032a57a5a0c7113a06f27ef66450cc5cd645620b6e5b0a4d6d6cfff54"),
    ];
    let cases = doc["cases"].as_array().unwrap();
    assert_eq!(cases.len(), sources.len());
    for (case, (height, digest)) in cases.iter().zip(sources) {
        assert_eq!(case["block"], height);
        assert_eq!(case["source_block_sha256"], digest);
    }
}

#[test]
fn every_holder_closes_once_at_the_end_of_the_block() {
    let config = parse(include_str!("../mainnet-sample.json")).unwrap();
    let doc: Value = serde_json::from_str(CASES).unwrap();
    let token = doc["token"].as_str().unwrap();
    for case in doc["cases"].as_array().unwrap() {
        let block = capture(case, &doc);
        let height = block.number;
        let mut rows = BTreeMap::new();
        // No raw slice may pass for a complete Ethereum block.
        assert!(project(&block, &config).is_err());
        for row in project(&common::as_short_block(block), &config).unwrap().balances {
            assert_eq!(prefixed(&row.contract.unwrap()), token);
            let holder = prefixed(&row.address);
            assert!(rows.insert(holder.clone(), row.amount).is_none(), "{height} duplicate {holder}");
        }

        // The spender has Approval logs and allowance writes but no balance change.
        assert!(!rows.contains_key("0x4da27a545c0c5b758a6ba100e3a049001de870f5"));
        let recipients = case["recipients"].as_array().unwrap();
        assert_eq!(recipients.len(), if height == 26_610_419 { 2 } else { 1 });
        for control in std::iter::once(case).chain(recipients) {
            let holder = control["holder"].as_str().unwrap();
            let fields = ARCHIVE
                .lines()
                .skip(1)
                .map(|line| line.split(',').collect::<Vec<_>>())
                .find(|f| f[0] == "eth" && f[1].parse::<u64>().unwrap() == height && f[4] == token && f[5] == holder)
                .unwrap();
            assert_eq!(fields[2], case["block_hash"]);
            assert_eq!(fields[3], case["parent_hash"]);
            assert_eq!(fields[7], control["archive_parent"]);
            assert_eq!(fields[8], control["archive_close"]);
            assert_eq!(rows.remove(holder).as_deref(), Some(fields[8]), "{height} {holder}");
        }

        // Ordinary holders outside the archive sample. These control values
        // come from the v0.7.8 ERC-20 Wasm replay of the original full blocks.
        let ordinary: &[(&str, &str)] = match height {
            26_610_419 => &[
                ("0x4674abc5796e1334b5075326b39b748bee9eaa34", "1077997730257184262971"),
                ("0xeff6cb8b614999d130e537751ee99724d01aa167", "231413639672679415883"),
            ],
            26_617_605 => &[],
            26_617_607 => &[
                ("0x33812e984d49ed5b44d75a008c12060e5076238c", "548615965378405515862"),
                ("0x4674abc5796e1334b5075326b39b748bee9eaa34", "1088031766233740324063"),
                ("0x4a00d2e63732932d00f3005c006141fe85000000", "257191304610228784"),
                ("0x7c90a3cd7ec80dd2f633ed562480abbeed3be546", "17496237442552890739"),
                ("0xe6e386c6d5a7370375fa95085bbb689eef755fba", "43303328139286493373"),
            ],
            _ => unreachable!(),
        };
        for &(holder, amount) in ordinary {
            assert_eq!(rows.remove(holder).as_deref(), Some(amount), "{height} {holder}");
        }
        assert!(rows.is_empty(), "{height} unexpected balances: {rows:?}");
    }
}
