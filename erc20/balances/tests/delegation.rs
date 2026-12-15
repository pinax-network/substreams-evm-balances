//! A packed debit with an exact allowance debit and ordinary recipient credit.
use erc20_balances::{decode_block, run};

#[test]
fn a_delegated_transfer_alone_cannot_identify_the_balance_width() {
    let block = decode_block(include_bytes!("fixtures/v078/eth-26617605-delegation.pb")).unwrap();
    let tx = block.transaction_traces.iter().find(|tx| tx.index == 263).unwrap();
    let call = tx.calls.iter().find(|c| c.index == 4).unwrap();
    let [allowance, sender, recipient] = call.storage_changes.as_slice() else {
        panic!("expected three writes")
    };
    let transfer = &call.logs[1];
    let from = &transfer.topics[1][12..];
    let to = &transfer.topics[2][12..];
    let plain = |bytes: &[u8]| {
        assert_eq!(&bytes[..16], &[0; 16]);
        u128::from_be_bytes(bytes[16..].try_into().unwrap())
    };
    let amount = plain(&transfer.data);
    assert_eq!(amount, 617_523_574_013_450_000);
    assert_eq!(plain(&allowance.old_value) - plain(&allowance.new_value), amount);
    assert_eq!(plain(&recipient.new_value) - plain(&recipient.old_value), amount);

    // Even two equal nonzero 72-bit fields above the balance stay unchanged.
    // The low 104 bits match both saved archive balances. The transfer alone
    // also fits a different closing amount under a 112-bit mask.
    assert_eq!(&sender.old_value[..19], &sender.new_value[..19]);
    assert_eq!(&sender.new_value[1..10], &sender.new_value[10..19]);
    assert_ne!(&sender.new_value[1..10], &[0; 9]);
    let low = |bytes: &[u8], bits: u32| u128::from_be_bytes(bytes[16..].try_into().unwrap()) & ((1u128 << bits) - 1);
    assert_eq!(low(&sender.old_value, 104), 553_756_091_827_429_422_487_081);
    assert_eq!(low(&sender.new_value, 104), 553_755_474_303_855_409_037_081);
    assert_ne!(low(&sender.new_value, 104), low(&sender.new_value, 112));
    for bits in [104, 112] {
        assert_eq!(low(&sender.old_value, bits) - low(&sender.new_value, bits), amount);
    }
    let rows = run(&block).unwrap().balances;
    let balance = |holder: &[u8]| {
        rows.iter()
            .find(|r| r.contract.as_ref() == Some(&transfer.address) && r.address == holder)
            .map(|r| r.amount.as_str())
    };
    assert_eq!(balance(from), None);
    assert_eq!(balance(to), Some("328850869989299910000"));
}
