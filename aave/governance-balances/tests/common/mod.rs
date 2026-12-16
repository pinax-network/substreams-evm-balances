use substreams_ethereum::pb::eth::v2::Block;

// The committed captures retain selected transactions only. Treat them as
// synthetic short blocks after verifying the original bytes. Only the index
// and gas accounting change. Calls, ordinals and effects stay intact.
pub fn as_short_block(mut block: Block) -> Block {
    let mut gas = 0;
    for (i, tx) in block.transaction_traces.iter_mut().enumerate() {
        tx.index = i as u32;
        gas += tx.gas_used;
        tx.receipt.as_option_mut().unwrap().cumulative_gas_used = gas;
    }
    block.header.as_option_mut().unwrap().gas_used = gas;
    block
}
