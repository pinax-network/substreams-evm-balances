//! Compare the current map's observed state with historical BSC archive
//! snapshots. These three captured transactions cover only the sampled
//! holders. A downstream consumer still needs a complete, continuous feed.
use super::*;
use serde_json::Value;

const PARAMS: &str = include_str!("../../epochs/bsc-aave-v3.json");
const ARCHIVE: &str = include_str!("../../tests/fixtures/archive-bsc-2026-12-15.json");
const BINDINGS: &str = include_str!("../../docs/evidence/epoch-binding-bsc-2026-09-22.json");

fn address(bytes: &[u8]) -> String {
    format!("0x{}", hex::encode(bytes))
}

fn lookup<'a>(entries: &'a Value, field: &str, expected: &str) -> &'a Value {
    entries.as_array().unwrap().iter().find(|entry| entry[field] == expected).unwrap()
}

// The protocol rounds the normalized reserve income half up. Revision 5
// then rounds the holder's amount down. Products exceed 128 bits.
fn normalized(index: &str, rate: &str, updated: &str, timestamp: u64) -> BigInt {
    let elapsed = timestamp.checked_sub(updated.parse().unwrap()).unwrap();
    let ray: BigInt = RAY.parse().unwrap();
    let interest = ray.clone() + rate.parse::<BigInt>().unwrap() * elapsed / 31_536_000u64;
    (index.parse::<BigInt>().unwrap() * interest + ray.clone() / 2u64) / ray
}

fn assert_balance(snapshot: &Value, holder: &str, scaled: &str, income: &BigInt) {
    let expected = lookup(&snapshot["holders"], "holder", holder);
    assert_eq!(scaled, expected["scaled"]);
    let product = scaled.parse::<BigInt>().unwrap() * income.clone();
    assert_eq!((product / RAY.parse::<BigInt>().unwrap()).to_string(), expected["amount"]);
}

#[test]
fn sampled_proxy_and_implementation_code_matches_the_historical_epoch() {
    let archive: Value = serde_json::from_str(ARCHIVE).unwrap();
    let history: Value = serde_json::from_str(BINDINGS).unwrap();
    let cfg = parse(PARAMS).unwrap();
    let pool = cfg.pool.unwrap();
    assert_eq!(archive["chain_id"], cfg.chain_id);
    let runtime = &archive["runtime"];
    for (proxy, implementation) in std::iter::once((&pool.address, &pool.implementation)).chain(cfg.markets.iter().map(|m| (&m.atoken, &m.implementation))) {
        let actual = lookup(runtime, "proxy", &address(proxy));
        let previous = lookup(&history["runtime_identities"], "proxy", &address(proxy));
        assert_eq!(actual["implementation"], address(implementation));
        assert_eq!(actual["implementation"], previous["implementation_found"]);
        assert_eq!(actual["proxy_code_hash"], previous["proxy_code_hash"]);
        assert_eq!(actual["implementation_code_hash"], previous["implementation_code_hash"]);
        let mut heights = Vec::new();
        for (number, block) in archive["blocks"].as_object().unwrap() {
            if *proxy == pool.address || block["markets"].as_array().unwrap().iter().any(|m| m["atoken"] == actual["proxy"]) {
                heights.push(number.parse::<u64>().unwrap());
            }
        }
        heights.sort_unstable();
        assert_eq!(actual["blocks"], serde_json::json!(heights));
    }
}

#[test]
fn captured_inputs_reproduce_reserve_income_and_holder_balances_at_both_clocks() {
    let cfg = parse(PARAMS).unwrap();
    let archive: Value = serde_json::from_str(ARCHIVE).unwrap();
    let mut pairs = 0;
    for capture in [WITHDRAW, SUPPLY, TWO_RESERVES] {
        let events = project(&decode(capture), &cfg).unwrap();
        let clock = &events.clocks[0];
        let current = &archive["blocks"][clock.number.to_string()];
        let parent = &archive["blocks"][(clock.number - 1).to_string()];
        assert_eq!(address(&clock.hash), current["hash"]);
        assert_eq!(address(&clock.parent_hash), parent["hash"]);
        assert_eq!(clock.timestamp, current["timestamp"]);
        assert_eq!(events.holder_basis.len(), current["markets"].as_array().unwrap().len());
        for row in &events.holder_basis {
            let market = cfg.markets.iter().find(|m| m.atoken == row.market && m.epoch == row.epoch).unwrap();
            assert_eq!(market.rounding, pb::Rounding::Floor);
            assert_eq!(row.basis_kind, pb::BasisKind::ScaledBalance);
            let field = |kind| global(&events, &hex::encode(&row.market), kind);
            let index = field(pb::StateField::AaveLiquidityIndex);
            let rate = field(pb::StateField::AaveCurrentLiquidityRate);
            let updated = field(pb::StateField::AaveLastUpdateTimestamp);
            let opening = (&index.previous_value, &rate.previous_value, &updated.previous_value, &row.previous_value);
            let closing = (&index.value, &rate.value, &updated.value, &row.value);
            for (block, (idx, apr, last, scaled)) in [(parent, opening), (current, closing)] {
                let expected = lookup(&block["markets"], "atoken", &address(&row.market));
                assert_eq!(address(&market.underlying), expected["underlying"]);
                assert_eq!(market.implementation_revision, expected["revision"].to_string());
                assert_eq!(*idx, expected["liquidity_index"]);
                assert_eq!(*apr, expected["current_liquidity_rate"]);
                assert_eq!(*last, expected["last_update_timestamp"].to_string());
                let income = normalized(idx, apr, last, block["timestamp"].as_u64().unwrap());
                assert_eq!(income.to_string(), expected["income"]);
                assert_balance(expected, &address(&row.holder), scaled, &income);
            }
            pairs += 1;
        }
    }
    assert_eq!(pairs, 4);
}

#[test]
fn unchanged_scaled_balance_earns_interest_without_a_new_holder_row() {
    let cfg = parse(PARAMS).unwrap();
    let archive: Value = serde_json::from_str(ARCHIVE).unwrap();
    let start = project(&decode(SUPPLY), &cfg).unwrap();
    let end = project(&decode(TWO_RESERVES), &cfg).unwrap();
    let holder = &start.holder_basis[0];
    assert!(end.holder_basis.iter().all(|r| r.holder != holder.holder));
    let old = |kind| &global(&start, AUSDT, kind).value;
    let updated = old(pb::StateField::AaveLastUpdateTimestamp);
    let index = old(pb::StateField::AaveLiquidityIndex);
    let rate = old(pb::StateField::AaveCurrentLiquidityRate);
    let timestamp = end.clocks[0].timestamp;
    assert_eq!(timestamp - start.clocks[0].timestamp, 89);
    let income = normalized(index, rate, updated, timestamp);
    assert!(income > index.parse::<BigInt>().unwrap());
    assert_eq!(income.to_string(), global(&end, AUSDT, pb::StateField::AaveLiquidityIndex).value);
    for n in [end.clocks[0].number - 1, end.clocks[0].number] {
        let block = &archive["blocks"][n.to_string()];
        assert_eq!(block["timestamp"], timestamp);
        let expected = lookup(&block["markets"], "atoken", &address(&holder.market));
        assert_balance(expected, &address(&holder.holder), &holder.value, &income);
    }

    // A legacy half-up holder conversion would overstate this close by one.
    let ray: BigInt = RAY.parse().unwrap();
    let product = holder.value.parse::<BigInt>().unwrap() * income;
    assert_eq!((product.clone() + ray.clone() / 2u64) / ray.clone(), product / ray + 1u64);
}
