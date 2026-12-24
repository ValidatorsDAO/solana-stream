//! What the benchmarks share: reading the inputs that `inputs/blocks.mjs` makes.

use std::{fs, path::Path};

use solana_stream_sdk::decode_entries;

pub mod shreds;

/// The small input kept in git: the first 64 transactions of a mainnet block.
pub const SAMPLE: &[u8] = include_bytes!("../inputs/sample.entries");

/// The blocks that `node bench/inputs/blocks.mjs` fetched, or the sample without them.
/// Returns the name of each input and its bytes.
pub fn inputs() -> Vec<(String, Vec<u8>)> {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("inputs/data");
    let mut blocks: Vec<_> = fs::read_dir(data)
        .into_iter()
        .flatten()
        .map(|file| file.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "entries"))
        .map(|path| {
            let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
            (name, fs::read(path).unwrap())
        })
        .collect();
    blocks.sort();
    if blocks.is_empty() {
        blocks.push(("sample".to_owned(), SAMPLE.to_vec()));
    }
    blocks
}

/// The messages of an input: each has a little-endian `u32` length in front, and is what one
/// message of a Shreds gRPC stream carries, a serialized `Vec<Entry>`.
pub fn messages(mut input: &[u8]) -> impl Iterator<Item = &[u8]> {
    std::iter::from_fn(move || {
        let (length, rest) = input.split_first_chunk()?;
        let (message, rest) = rest.split_at(u32::from_le_bytes(*length) as usize);
        input = rest;
        Some(message)
    })
}

/// Decodes every message of an input. Returns the number of transactions.
pub fn decode(input: &[u8]) -> usize {
    messages(input)
        .flat_map(|message| decode_entries(message).unwrap())
        .map(|entry| entry.transactions.len())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use shreds::{datagrams, receive, Delivery};
    use solana_message::VersionedMessage;

    #[test]
    fn the_sample_is_signed_mainnet_transactions_of_every_version() {
        let mut versions = [0; 3];
        for message in messages(SAMPLE) {
            let [entry] = &decode_entries(message).unwrap()[..] else {
                panic!("one entry in each message");
            };
            for transaction in &entry.transactions {
                transaction.verify_and_hash_message().unwrap();
                versions[match transaction.message {
                    VersionedMessage::Legacy(_) => 0,
                    VersionedMessage::V0(_) => 1,
                    VersionedMessage::V1(_) => 2,
                }] += 1;
            }
        }
        // As in inputs/blocks.json.
        assert_eq!(versions, [9, 28, 27]);
    }

    #[tokio::test]
    async fn every_delivery_yields_every_transaction() {
        let sent = datagrams(SAMPLE, Delivery::Ordered).len();
        for delivery in Delivery::ALL {
            let arrived = datagrams(SAMPLE, delivery);
            assert_eq!(arrived.len() < sent, matches!(delivery, Delivery::Lossy));
            assert_eq!(receive(&arrived).await, 64, "{delivery:?}");
        }
    }
}
