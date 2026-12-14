//! Corroborate a pair of keyed closing reads against packed storage.
//! The reads supply the balances. A field match alone never supplies a row.
use super::{word, Net, Word};

/// Both sides must agree on the field and move by the exact signed flow.
/// Check only the two shapes observed with matching reads on both sides.
/// A high 96-bit field leaves nonzero metadata untouched. For a low 64-bit
/// field, the change above it explains why the whole word did not vote.
pub(super) fn matches(before: [&Word; 2], after: [&Word; 2], balances: [&Word; 2], flows: [&Net; 2]) -> bool {
    let mut total = *flows[0];
    total.merge(flows[1]);
    if flows[0].is_zero() || !total.is_zero() || before.into_iter().chain(after).any(|w| w[..16] == [0; 16]) {
        return false;
    }

    let agrees = |i: usize, old: &[u8], new: &[u8]| {
        let mut delta = Net::default();
        delta.add(balances[i]);
        delta.sub(&word(old).unwrap());
        word(new).as_ref() == Some(balances[i]) && delta == *flows[i]
    };
    let high = (0..2).all(|i| before[i][12..] != [0; 20] && before[i][12..] == after[i][12..] && agrees(i, &before[i][..12], &after[i][..12]));
    let low = (0..2).all(|i| before[i][..24] != after[i][..24] && agrees(i, &before[i][24..], &after[i][24..]));
    high ^ low
}

#[cfg(test)]
mod tests {
    use super::super::topic;
    use super::*;

    fn check(before: [Word; 2], after: [Word; 2], balances: [u64; 2], amount: u64) -> bool {
        let amount = word(&amount.to_be_bytes()).unwrap();
        let mut debit = Net::default();
        let mut credit = Net::default();
        debit.sub(&amount);
        credit.add(&amount);
        let values = balances.map(|v| word(&v.to_be_bytes()).unwrap());
        matches(before.each_ref(), after.each_ref(), values.each_ref(), [&debit, &credit])
    }

    #[test]
    fn high_field_requires_unchanged_metadata_and_both_reads() {
        // Ethereum 26610418, transaction 168.
        let before = [
            topic("0000000019b5c21d4bb481640000000000000000030000000000000000000000"),
            topic("000000006b99ffc0a11873ba0000000000000000030000000000000000000000"),
        ];
        let mut after = [
            topic("0000000018523b549add89640000000000000000030000000000000000000000"),
            topic("000000006cfd868951ef6bba0000000000000000030000000000000000000000"),
        ];
        let values = [1_752_528_439_562_045_796, 7_853_581_249_547_299_770];
        let amount = 100_071_813_250_742_272;
        assert!(check(before, after, values, amount));
        assert!(!check(before, after, [values[0], values[1] + 1], amount));
        after[0][31] ^= 1;
        assert!(!check(before, after, values, amount));
    }

    #[test]
    fn low_field_requires_metadata_change_and_exact_flows() {
        // Ethereum 26617605, transaction 202.
        let before = [
            topic("000000000000000000006b1da5af0087000006fc163c59d800000728befc3504"),
            topic("000000000000000000006b1c9eff0087000002294bb69a7c000002371d667d58"),
        ];
        let mut after = [
            topic("000000000000000000006b1de00b00870000064a82e832d100000672b7c69fc4"),
            topic("000000000000000000006b1de00b0087000002dadf0ac181000002ed249c1298"),
        ];
        let values = [7_089_779_285_956, 3_217_544_712_856];
        let amount = 781_805_000_000;
        assert!(check(before, after, values, amount));
        assert!(!check(before, after, values, amount + 1));
        after[1][..24].copy_from_slice(&before[1][..24]);
        assert!(!check(before, after, values, amount));
    }
}
