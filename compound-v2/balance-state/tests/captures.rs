//! Replay a cUSDC liquidation and a cETH redemption. All archive calls
//! are fixed observations. Neither test enables default markets.
use buffa::Message;
use compound_v2_balance_state::{parse, project};
use proto::pb::evm::balance_state::v1::{BasisKind, StateField};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use substreams::scalar::BigInt;
use substreams_ethereum::pb::eth::v2::Block;

const LAYOUT: &str = include_str!("fixtures/mainnet-ctoken-epochs.json");
const CAPTURES: &str = include_str!("fixtures/mainnet-replay.json");

fn hex(bytes: &[u8]) -> String {
    format!("0x{}", hex::encode(bytes))
}

fn capture(market: &str, bytes: &[u8]) -> (Value, Block) {
    let doc: Value = serde_json::from_str(CAPTURES).unwrap();
    let case = doc["cases"].as_array().unwrap().iter().find(|v| v["market"] == market).unwrap().clone();
    let active = &case["active"];
    assert_eq!(hex::encode(Sha256::digest(bytes)), case["fixture_sha256"]);
    let block = Block::decode_from_slice(bytes).unwrap();
    assert_eq!(block.number, active["number"]);
    assert_eq!(hex(&block.hash), active["hash"]);
    assert_eq!(hex(&block.header.as_option().unwrap().parent_hash), case["before"]["hash"]);
    assert_eq!(active["parent"], case["before"]["hash"]);
    assert_eq!(case["idle"]["parent"], active["hash"]);
    let tx = block.transaction_traces.iter().find(|tx| tx.index == case["tx_index"]).unwrap();
    assert_eq!(hex(&tx.hash), case["tx_hash"]);
    assert!(tx
        .calls
        .iter()
        .any(|call| { hex(&call.caller) == case["address"] && hex(&call.address) == case["runtime"]["rateModel"]["address"] }));
    (case, block)
}

fn integer(v: &Value) -> BigInt {
    v.as_str().unwrap().parse().unwrap()
}

// Evaluate the two captured markets with their own per-block getters. The
// observed utilization is below each kink. Preserve each Solidity division.
#[test]
fn archive_getters_agree_with_separate_share_and_accrued_values() {
    let doc: Value = serde_json::from_str(CAPTURES).unwrap();
    let scale = BigInt::from(1_000_000_000_000_000_000u64);
    for case in doc["cases"].as_array().unwrap() {
        let model = &case["model"];
        assert_eq!(case["idle"]["fields"], case["active"]["fields"]);
        assert_eq!(case["idle"]["holders"], case["active"]["holders"]);
        for point in ["before", "active", "idle"] {
            let snapshot = &case[point];
            let f = &snapshot["fields"];
            assert_eq!(f["interestRateModel"], case["runtime"]["rateModel"]["address"]);
            let borrows = integer(&f["totalBorrows"]);
            let assets = integer(&f["getCash"]) + &borrows - integer(&f["totalReserves"]);
            let shares = integer(&f["totalSupply"]);
            let utilization = &borrows * &scale / &assets;
            assert!(utilization < integer(&model["kink"]));
            let rate = integer(&model["baseRatePerBlock"]) + utilization * integer(&model["multiplierPerBlock"]) / &scale;
            assert_eq!(rate.to_string(), f["borrowRatePerBlock"]);
            let elapsed = BigInt::from(snapshot["number"].as_u64().unwrap()) - integer(&f["accrualBlockNumber"]);
            assert!(elapsed >= 0);
            let interest = &rate * &elapsed * &borrows / &scale;
            let reserve = &interest * integer(&f["reserveFactorMantissa"]) / &scale;
            assert_eq!((&assets * &scale / &shares).to_string(), f["exchangeRateStored"]);
            let current = (assets + interest - reserve) * &scale / shares;
            assert_eq!(current.to_string(), f["exchangeRateCurrent"]);
            for h in snapshot["holders"].as_object().unwrap().values() {
                assert_eq!((integer(&h["balanceOf"]) * &current / &scale).to_string(), h["balanceOfUnderlying"]);
            }
            // Both samples had a 100% reserve factor. Checking only the
            // exchange rate would let a missing accrual go unnoticed.
            if point == "before" {
                let after = &case["active"]["fields"];
                let factor = rate * (elapsed + BigInt::from(1));
                let index = integer(&f["borrowIndex"]);
                assert_eq!((&index + &factor * &index / &scale).to_string(), after["borrowIndex"]);
                assert_eq!((&borrows + factor * &borrows / &scale).to_string(), after["totalBorrows"]);
            }
        }
    }
}

#[test]
fn cusdc_liquidation_matches_all_six_market_changes_and_both_holders() {
    let (case, block) = capture("cUSDC", include_bytes!("fixtures/eth-26616603.pb"));
    assert_eq!(case["fixture_sha256"], case["active"]["source_sha256"]);
    assert_eq!(block.transaction_traces.len(), case["active"]["transactions"]);
    let mut params: Value = serde_json::from_str(LAYOUT).unwrap();
    let mut market = params["markets"][0].take();
    assert_eq!(
        market["rate_model"]["address"].as_str().unwrap().to_lowercase(),
        case["runtime"]["rateModel"]["address"]
    );
    assert_eq!(market["rate_model"]["constants"]["blocks_per_year"], case["model"]["blocksPerYear"]);
    market["underlying"]["implementation"] = case["runtime"]["underlyingImplementation"]["address"].clone();
    check_captured_market(case, block, params, market);
}

#[test]
fn ceth_redemption_uses_the_reviewed_jump_model_and_native_cash() {
    let (case, block) = capture("cETH", include_bytes!("fixtures/eth-26612388-tx111.pb"));
    let mut params: Value = serde_json::from_str(LAYOUT).unwrap();
    let mut market = params["markets"][1].take();
    market["rate_model"] = json!({
        "address": case["runtime"]["rateModel"]["address"],
        "model_id": "compound-v2/legacy-jump-rate-model-v2-2628000",
        "source_pin": format!("sha256:{}", case["runtime"]["rateModel"]["sha256"].as_str().unwrap()),
        "slots": params["markets"][0]["rate_model"]["slots"],
        "constants": {"blocks_per_year": case["model"]["blocksPerYear"]}
    });
    check_captured_market(case, block, params, market);
}

fn check_captured_market(case: Value, block: Block, mut params: Value, mut market: Value) {
    market["activation_block"] = case["before"]["number"].clone();
    params["markets"] = json!([market]);
    let config = parse(&params.to_string()).unwrap();
    let events = project(&block, &config).unwrap();
    assert_eq!(events.clocks[0].timestamp, case["active"]["timestamp"]);
    let fields = [
        (StateField::CompoundV2TotalCash, "getCash"),
        (StateField::CompoundV2TotalBorrows, "totalBorrows"),
        (StateField::CompoundV2TotalReserves, "totalReserves"),
        (StateField::CompoundV2TotalSupply, "totalSupply"),
        (StateField::CompoundV2BorrowIndex, "borrowIndex"),
        (StateField::CompoundV2AccrualBlockNumber, "accrualBlockNumber"),
    ];
    assert_eq!(events.global_state.len(), fields.len());
    for (field, name) in fields {
        let row = events.global_state.iter().find(|row| row.field == field).unwrap();
        assert_eq!(hex(&row.market), case["address"]);
        assert_eq!(row.previous_value, case["before"]["fields"][name]);
        assert_eq!(row.value, case["active"]["fields"][name]);
        if field == StateField::CompoundV2TotalCash {
            if case["market"] == "cETH" {
                assert_eq!(row.storage_contract, row.market);
                assert!(row.storage_slot.is_empty());
            } else {
                assert_eq!(hex(&row.storage_contract), case["active"]["fields"]["underlying"]);
            }
        }
    }
    assert_eq!(events.holder_basis.len(), case["active"]["holders"].as_object().unwrap().len());
    for (holder, h) in case["active"]["holders"].as_object().unwrap() {
        let row = events.holder_basis.iter().find(|row| hex(&row.holder) == *holder).unwrap();
        assert_eq!(row.basis_kind, BasisKind::Shares);
        assert_eq!(row.previous_value, case["before"]["holders"][holder]["balanceOf"]);
        assert_eq!(row.value, h["balanceOf"]);
        // The liquidator received and redeemed all shares in this transaction.
        assert_eq!(row.change_count, if row.value == "0" && row.previous_value == "0" { 2 } else { 1 });
    }
    let mut broken = block;
    for call in broken.transaction_traces.iter_mut().flat_map(|tx| &mut tx.calls) {
        call.keccak_preimages.clear();
    }
    assert!(project(&broken, &config).unwrap_err().to_string().contains("unresolved storage"));
}

#[test]
fn ceth_observed_jump_model_cannot_reuse_the_historical_white_paper_binding() {
    let (case, _) = capture("cETH", include_bytes!("fixtures/eth-26612388-tx111.pb"));
    let mut params: Value = serde_json::from_str(LAYOUT).unwrap();
    let mut market = params["markets"][1].take();
    let actual = &case["runtime"]["rateModel"]["address"];
    assert_ne!(market["rate_model"]["address"].as_str().unwrap().to_lowercase(), *actual);
    assert_eq!(case["model"]["blocksPerYear"], "2628000");
    market["activation_block"] = case["before"]["number"].clone();
    market["rate_model"] = json!({
        "address": actual,
        "model_id": "unqualified-ceth-model",
        "source_pin": case["runtime"]["rateModel"]["sha256"],
        "constants": {"blocks_per_year": case["model"]["blocksPerYear"]}
    });
    params["markets"] = json!([market]);
    assert!(parse(&params.to_string()).unwrap_err().to_string().contains("blocks_per_year"));
}
