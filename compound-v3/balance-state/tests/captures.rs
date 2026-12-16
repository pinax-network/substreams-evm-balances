//! Four non-contiguous mainnet samples. Rebuild supply and debt from projected
//! principal, market words, constants and a clock. All RPC results are saved.
use buffa::Message;
use compound_v3_balance_state::{parse, project, Config};
use proto::pb::evm::balance_state::v1::{BasisKind, Events, StateField as Field};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use substreams_ethereum::pb::eth::v2::Block;

const CAPTURES: &str = include_str!("fixtures/mainnet-replay.json");
const LAYOUT: &str = include_str!("fixtures/mainnet-cusdcv3-epoch.json");

fn hex(bytes: &[u8]) -> String {
    format!("0x{}", hex::encode(bytes))
}

fn load(case: &Value) -> Block {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(case["file"].as_str().unwrap());
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(hex::encode(Sha256::digest(&bytes)), case["fixture_sha256"]);
    let b = Block::decode_from_slice(&bytes).unwrap();
    let [tx] = b.transaction_traces.as_slice() else {
        panic!("expected one retained transaction")
    };
    assert_eq!(tx.index, case["tx_index"]);
    assert_eq!(hex(&tx.hash), case["tx_hash"]);
    assert_eq!(b.number, case["active"]["number"]);
    assert_eq!(hex(&b.hash), case["active"]["hash"]);
    assert_eq!(hex(&b.header.as_option().unwrap().parent_hash), case["before"]["hash"]);
    assert_eq!(case["active"]["parent"], case["before"]["hash"]);
    assert_eq!(case["idle"]["parent"], case["active"]["hash"]);
    assert!(tx.calls.iter().any(|call| {
        call.call_type == substreams_ethereum::pb::eth::v2::CallType::Delegate
            && hex(&call.caller) == case["address"]
            && hex(&call.address) == case["runtime"]["implementation"]["address"]
    }));
    b
}

// Use the compiler-checked slot layout but bind the observed implementation
// and its getters. The test starts a fresh epoch at each captured transaction.
fn binding(case: &Value) -> Config {
    let mut params: Value = serde_json::from_str(LAYOUT).unwrap();
    let market = &mut params["markets"][0];
    let imm = &case["immutables"];
    assert_eq!(market["comet"].as_str().unwrap().to_lowercase(), case["address"]);
    assert_eq!(market["base_token"].as_str().unwrap().to_lowercase(), imm["baseToken"]);
    market["activation_block"] = case["active"]["number"].clone();
    market["implementation"] = case["runtime"]["implementation"]["address"].clone();
    market["source_pin"] = json!(format!(
        "Comet storage @f766f515, mainnet-replay.json getter sample at {}",
        case["active"]["number"]
    ));
    market["immutables"] = json!({
        "supply_kink": imm["supplyKink"],
        "supply_rate_slope_low": imm["supplyPerSecondInterestRateSlopeLow"],
        "supply_rate_slope_high": imm["supplyPerSecondInterestRateSlopeHigh"],
        "supply_rate_base": imm["supplyPerSecondInterestRateBase"],
        "borrow_kink": imm["borrowKink"],
        "borrow_rate_slope_low": imm["borrowPerSecondInterestRateSlopeLow"],
        "borrow_rate_slope_high": imm["borrowPerSecondInterestRateSlopeHigh"],
        "borrow_rate_base": imm["borrowPerSecondInterestRateBase"],
        "base_scale": imm["baseScale"],
        "base_index_scale": imm["baseIndexScale"],
        "factor_scale": imm["factorScale"]
    });
    parse(&params.to_string()).unwrap()
}

// Integer arithmetic for these bounded samples. Compute utilization at the
// stored indices, then project both indices independently to the target time.
fn indices(events: &Events, previous: bool, timestamp: u64) -> (u128, u128) {
    let value = |field: Field| -> u128 {
        let row = events.global_state.iter().find(|g| g.field == field).unwrap();
        let v = if previous && !row.previous_value.is_empty() {
            &row.previous_value
        } else {
            &row.value
        };
        v.parse().unwrap()
    };
    let scale = value(Field::CometBaseIndexScale);
    let factor = value(Field::CometFactorScale);
    let elapsed = u128::from(timestamp) - value(Field::CometLastAccrualTime);
    let supply_index = value(Field::CometBaseSupplyIndex);
    let borrow_index = value(Field::CometBaseBorrowIndex);
    let supply = value(Field::CometTotalSupplyBase) * supply_index / scale;
    let borrow = value(Field::CometTotalBorrowBase) * borrow_index / scale;
    let utilization = borrow * factor / supply;
    let accrue = |index, kink, base, slope| {
        assert!(utilization < value(kink));
        let rate = value(base) + value(slope) * utilization / factor;
        index + index * rate * elapsed / factor
    };
    (
        accrue(supply_index, Field::CometSupplyKink, Field::CometSupplyRateBase, Field::CometSupplyRateSlopeLow),
        accrue(borrow_index, Field::CometBorrowKink, Field::CometBorrowRateBase, Field::CometBorrowRateSlopeLow),
    )
}

#[test]
fn projected_words_match_the_archive_including_accrual_without_a_holder_write() {
    let doc: Value = serde_json::from_str(CAPTURES).unwrap();
    let mut comparisons = 0;
    let mut borrower_comparisons = 0;
    for case in doc["cases"].as_array().unwrap() {
        let b = load(case);
        let out = project(&b, &binding(case)).unwrap();
        let now = out.clocks[0].timestamp;
        assert_eq!(now, case["active"]["timestamp"]);
        assert_eq!(case["active"]["fields"], case["idle"]["fields"]);
        assert_eq!(out.global_state.len(), 17); // six fields and eleven constants
        for (field, i) in [
            (Field::CometBaseSupplyIndex, 0),
            (Field::CometBaseBorrowIndex, 1),
            (Field::CometTotalSupplyBase, 4),
            (Field::CometTotalBorrowBase, 5),
            (Field::CometLastAccrualTime, 6),
            (Field::CometPauseFlags, 7),
        ] {
            let row = out.global_state.iter().find(|g| g.field == field).unwrap();
            assert_eq!(row.previous_value, case["before"]["fields"]["totalsBasic"][i]);
            assert_eq!(row.value, case["active"]["fields"]["totalsBasic"][i]);
        }
        // The pre-write indices projected to this transaction's timestamp
        // must reproduce both new stored indices exactly.
        assert_eq!(indices(&out, true, now), indices(&out, false, now));
        assert_eq!(out.holder_basis.len(), case["active"]["holders"].as_object().unwrap().len());
        for (holder, _) in case["active"]["holders"].as_object().unwrap() {
            let h = out.holder_basis.iter().find(|h| hex(&h.holder) == *holder).unwrap();
            assert_eq!(h.basis_kind, BasisKind::SignedPrincipal);
            assert!(h.signed);
            assert_eq!(h.change_count, if h.value == "0" { 2 } else { 1 });
            for point in ["before", "active", "idle"] {
                let expected = &case[point]["holders"][holder];
                let previous = point == "before";
                let p = if previous { &h.previous_value } else { &h.value };
                assert_eq!(p, &expected["principal"]);
                let (supply_index, borrow_index) = indices(&out, previous, case[point]["timestamp"].as_u64().unwrap());
                let principal = p.parse::<i128>().unwrap();
                let amount = principal.unsigned_abs();
                let scale = 1_000_000_000_000_000;
                let (supply, debt) = if principal < 0 {
                    borrower_comparisons += 1;
                    (0, amount * borrow_index / scale)
                } else {
                    (amount * supply_index / scale, 0)
                };
                assert_eq!(supply.to_string(), expected["balanceOf"]);
                assert_eq!(debt.to_string(), expected["borrowBalanceOf"]);
                if point == "idle" && amount > 0 {
                    let (metric, value) = if principal < 0 { ("borrowBalanceOf", debt) } else { ("balanceOf", supply) };
                    let prior = case["active"]["holders"][holder][metric].as_str().unwrap();
                    assert!(value > prior.parse::<u128>().unwrap());
                }
                comparisons += 1;
            }
        }
    }
    assert_eq!(comparisons, 15);
    assert_eq!(borrower_comparisons, 3);
}

#[test]
fn a_missing_holder_preimage_cannot_be_replaced_by_a_transfer_amount() {
    let doc: Value = serde_json::from_str(CAPTURES).unwrap();
    for case in doc["cases"].as_array().unwrap() {
        let mut b = load(case);
        let config = binding(case);
        let row = project(&b, &config).unwrap().holder_basis.remove(0);
        for call in &mut b.transaction_traces[0].calls {
            call.keccak_preimages.remove(&hex::encode(&row.storage_slot));
        }
        assert!(project(&b, &config).unwrap_err().to_string().contains("unresolved storage"));
    }
}
