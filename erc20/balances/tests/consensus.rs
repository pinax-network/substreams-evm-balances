//! BSC 139006283, transaction 40. Agreement on a delta alone or on a
//! closing value alone must not break a tie.
use buffa::Message;
use erc20_balances::run;
use substreams_ethereum::pb::eth::v2 as eth;

const SET: usize = 44;
const PROCESS: usize = 46;

fn fixture() -> eth::Block {
    eth::Block::decode_from_slice(include_bytes!("fixtures/v078/bsc-139006283-consensus.pb")).unwrap()
}

fn balances(block: &eth::Block) -> Vec<String> {
    let token = &block.transaction_traces[0].calls[SET].address;
    run(block)
        .unwrap()
        .balances
        .into_iter()
        .filter(|b| b.contract.as_deref() == Some(token))
        .map(|b| b.amount)
        .collect()
}

fn rejects(change: impl FnOnce(&mut [eth::Call])) {
    let mut block = fixture();
    change(&mut block.transaction_traces[0].calls);
    assert!(balances(&block).is_empty());
}

#[test]
fn tracker_requires_two_matching_intervals_and_the_absolute_target() {
    let block = fixture();
    let calls = &block.transaction_traces[0].calls;
    // The preceding setter requests a nonzero amount for a different
    // holder. It has no writes, and the archive reads both returned zero.
    let other = &calls[SET - 1];
    assert_eq!(other.address, calls[SET].address);
    assert_eq!(other.input[..4], calls[SET].input[..4]);
    assert_ne!(other.input[4..36], calls[SET].input[4..36]);
    assert_ne!(other.input[36..], [0; 32]);
    assert!(other.storage_changes.is_empty());
    assert_eq!(balances(&block), ["9985698351693531348690"]);
    rejects(|c| c[SET - 1].begin_ordinal = c[SET].begin_ordinal);
    rejects(|c| c[SET].input[0] ^= 1);
    rejects(|c| c[SET].input[35] ^= 1);
    rejects(|c| c[SET].input[67] ^= 1);
    rejects(|c| c[SET].input.push(0));
    rejects(|c| c[SET].storage_changes[0].old_value[31] ^= 1);
    rejects(|c| c[SET].logs[0].ordinal = 2565);
    rejects(|c| c[SET].logs[0].topics[1][31] = 1);
    for index in [1, 3] {
        // Both bases still vote for the exact same mint, but one has
        // endpoints one unit higher than the other.
        rejects(|c| {
            let write = &mut c[SET].storage_changes[index];
            write.old_value[31] += 1;
            write.new_value[31] += 1;
        });
        rejects(|c| c[SET].storage_changes[index].old_value[31] ^= 1);
        rejects(|c| c[SET].storage_changes[index].new_value[31] ^= 1);
        rejects(|c| {
            let key = hex::encode(&c[SET].storage_changes[index].key);
            c[SET].keccak_preimages.remove(&key);
        });
    }
}

#[test]
fn tracker_requires_every_other_write_to_be_explained() {
    rejects(|c| c[SET].storage_changes[2].old_value[31] ^= 1);
    rejects(|c| c[SET].logs[1].data[31] ^= 1);
    rejects(|c| c[SET].logs[2].topics[1][31] ^= 1);
    rejects(|c| c[PROCESS].input[0] ^= 1);
    rejects(|c| c[PROCESS].return_data[95] ^= 1);
    rejects(|c| c[PROCESS].storage_changes[0].new_value[31] ^= 1);
    rejects(|c| c[PROCESS].logs[1].topics[2][31] ^= 1);
    rejects(|c| {
        let mut later = c[SET].storage_changes[1].clone();
        later.old_value = later.new_value.clone();
        later.new_value[31] += 1;
        later.ordinal = 2669;
        c[PROCESS].storage_changes.push(later);
    });
}

#[test]
fn no_tracker_recovery_with_conflicting_or_scaled_reads() {
    for selector in [[0x70, 0xa0, 0x82, 0x31], [0x1d, 0xa2, 0x4f, 0x3e]] {
        rejects(|c| {
            let mut read = c[SET - 1].clone();
            read.input = [selector.as_slice(), &c[SET].input[4..36]].concat();
            read.return_data = vec![0; 32];
            c[SET - 1] = read;
        });
    }
}
