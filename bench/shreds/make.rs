use solana_hash::Hash;
use solana_keypair::Keypair;
use solana_ledger::shred::{ProcessShredsStats, Shredder};
use solana_stream_bench::{messages, SLOT};
use solana_stream_sdk::decode_entries;

/// The shreds of one slot that carries the messages of an input, signed with a fixed key: for
/// each erasure batch its 32 data shreds, then its 32 coding shreds. Each shred has its
/// length in front, like the messages.
pub fn shreds(entries: &[u8]) -> Vec<u8> {
    let leader = Keypair::new_from_array([7; 32]);

    let shredder = Shredder::new(SLOT, SLOT - 1, 0, 1).unwrap();

    let mut messages = messages(entries).peekable();
    let (mut root, mut next_data, mut next_code) = (Hash::default(), 0, 0);
    let mut file = Vec::new();
    while let Some(message) = messages.next() {
        for shred in shredder.make_merkle_shreds_from_entries(
            &leader,
            &decode_entries(message).unwrap(),
            messages.peek().is_none(),
            root,
            next_data,
            next_code,
            &mut ProcessShredsStats::default(),
        ) {
            let payload = shred.payload();
            file.extend((payload.len() as u32).to_le_bytes());
            file.extend_from_slice(payload);
            root = shred.merkle_root().unwrap();
            let next = if shred.is_data() {
                &mut next_data
            } else {
                &mut next_code
            };
            *next = shred.index() + 1;
        }
    }
    file
}
