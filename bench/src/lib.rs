//! What the benchmarks share: reading the inputs that `inputs/blocks.mjs` makes.

use std::{fs, path::Path};

use solana_stream_sdk::decode_entries;

pub mod shreds;

/// The slot that the shreds belong to.
pub const SLOT: u64 = 1_000;

pub struct Input {
    pub name: String,
    /// The messages of a Shreds gRPC stream. See [`messages`].
    pub entries: Vec<u8>,
    /// The same entries as shreds, one after the other in the same way.
    pub shreds: Vec<u8>,
}

impl Input {
    /// Reads `<path>.entries` and `<path>.shreds`.
    fn read(path: &Path) -> Self {
        let shreds = fs::read(path.with_extension("shreds"));
        Self {
            name: path.file_stem().unwrap().to_str().unwrap().to_owned(),
            entries: fs::read(path.with_extension("entries")).unwrap(),
            shreds: shreds.expect("no .shreds file: bench/README.md says how to make it"),
        }
    }
}

fn folder() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/inputs"))
}

/// The small input kept in git: the first 64 transactions of a mainnet block.
pub fn sample() -> Input {
    Input::read(&folder().join("sample"))
}

/// The blocks that `node bench/inputs/blocks.mjs` fetched, or the sample without them.
pub fn inputs() -> Vec<Input> {
    let mut paths: Vec<_> = fs::read_dir(folder().join("data"))
        .into_iter()
        .flatten()
        .map(|file| file.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "entries"))
        .collect();
    paths.sort();
    if paths.is_empty() {
        return vec![sample()];
    }
    paths.iter().map(|path| Input::read(path)).collect()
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
        for message in messages(&sample().entries) {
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
        let shreds = sample().shreds;
        let sent: Vec<_> = messages(&shreds).collect();
        for delivery in Delivery::ALL {
            let arrived = datagrams(&shreds, delivery, 1);
            let in_order = arrived
                .iter()
                .map(|d| &d.payload[..])
                .eq(sent.iter().copied());
            assert_eq!(in_order, matches!(delivery, Delivery::Ordered));
            assert_eq!(
                arrived.len() < sent.len(),
                matches!(delivery, Delivery::Lossy)
            );
            assert_eq!(receive(&arrived).await, 64, "{delivery:?}");
        }
    }
}
