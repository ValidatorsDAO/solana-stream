//! The inputs: shreds of Agave's `Shredder`, from a seeded source.

use solana_entry::entry::Entry;
use solana_hash::Hash;
use solana_keypair::Keypair;
use solana_ledger::shred::{self as agave, layout as agave_layout, ProcessShredsStats, Shredder};
use solana_signer::Signer;
use solana_stream_sdk::shred::{self as sdk};
use std::{
    collections::{HashMap, HashSet},
    sync::OnceLock,
};

/// One `Shredder` call: an entry batch or a data slice, shredded by `leader`.
pub struct Batch {
    pub label: String,
    pub leader: Keypair,
    pub shreds: Vec<agave::Shred>,
    /// The entries, for batches made from entries.
    pub entries: Option<Vec<Entry>>,
}

impl Batch {
    pub fn data_payloads(&self) -> Vec<Vec<u8>> {
        self.shreds
            .iter()
            .filter(|shred| shred.is_data())
            .map(|shred| shred.payload().to_vec())
            .collect()
    }

    pub fn payloads(&self) -> Vec<Vec<u8>> {
        self.shreds.iter().map(|s| s.payload().to_vec()).collect()
    }
}

/// A deterministic pseudo-random source (SplitMix64) for the tests' choices.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    pub fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| self.next() as u8).collect()
    }

    pub fn hash(&mut self) -> Hash {
        Hash::new_from_array(self.bytes(32).try_into().unwrap())
    }

    /// A key derived from this source, so that runs repeat exactly.
    pub fn keypair(&mut self) -> Keypair {
        Keypair::new_from_array(self.bytes(32).try_into().unwrap())
    }
}

/// Tick entries and entries with signed transactions.
pub fn entries(rng: &mut Rng, count: usize, with_transactions: bool) -> Vec<Entry> {
    use solana_message::Message;
    use solana_stream_sdk::VersionedTransaction;
    let signer = rng.keypair();
    (0..count)
        .map(|i| {
            let transactions = if with_transactions {
                (0..1 + i % 3)
                    .map(|_| {
                        let message = solana_message::VersionedMessage::Legacy(
                            Message::new_with_blockhash(&[], Some(&signer.pubkey()), &rng.hash()),
                        );
                        VersionedTransaction::try_new(message, &[&signer]).unwrap()
                    })
                    .collect()
            } else {
                vec![]
            };
            Entry {
                num_hashes: rng.below(1 << 20),
                hash: rng.hash(),
                transactions,
            }
        })
        .collect()
}

/// Data and coding shreds in the order the Shredder returns them: batch by batch.
pub fn by_erasure_batch(data: Vec<agave::Shred>, code: Vec<agave::Shred>) -> Vec<agave::Shred> {
    let mut shreds: Vec<_> = data.into_iter().chain(code).collect();
    shreds.sort_by_key(agave::Shred::fec_set_index);
    shreds
}

pub fn make_batches() -> Vec<Batch> {
    // Data capacity of an unsigned and a resigned data shred of a 32:32 batch, and of a
    // whole batch: the sizes where the Shredder's output changes shape.
    let capacity = agave::ShredData::capacity(sdk::PROOF_ENTRIES_FOR_32_32_BATCH, false).unwrap();
    let capacity_resigned =
        agave::ShredData::capacity(sdk::PROOF_ENTRIES_FOR_32_32_BATCH, true).unwrap();
    let batch = sdk::DATA_SHREDS_PER_FEC_BLOCK * capacity;
    let batch_resigned = sdk::DATA_SHREDS_PER_FEC_BLOCK * capacity_resigned;
    let mut rng = Rng(0x5eed_0001);
    let mut stats = ProcessShredsStats::default();
    let mut batches = Vec::new();
    // (slot, parent, reference tick, shred version, next data index, next code index)
    let layouts: [(u64, u64, u8, u16, u32, u32); 6] = [
        (0, 0, 0, 0, 0, 0),
        (1, 0, 1, 42, 0, 0),
        (1_000, 999, 63, 1, 32, 32),
        (400_000_000, 399_999_998, 64, u16::MAX, 64, 96),
        (
            u64::MAX,
            u64::MAX - u64::from(u16::MAX),
            255,
            7,
            1_000,
            2_000,
        ),
        (77, 3, 17, 9, 32_768 - 4 * 32, 32_768 - 4 * 32),
    ];
    let mut push = |label: String, leader: Keypair, shreds: Vec<agave::Shred>, entries| {
        batches.push(Batch {
            label,
            leader,
            shreds,
            entries,
        })
    };
    for (layout, &(slot, parent, tick, version, next_data, next_code)) in layouts.iter().enumerate()
    {
        let shredder = Shredder::new(slot, parent, tick, version).expect("valid shredder");
        let last = layout == 5;
        // Entry batches of several sizes, from none to several erasure batches.
        let counts: &[usize] = if last {
            &[0, 40]
        } else {
            &[0, 1, 3, 33, 400, 600]
        };
        for &count in counts {
            for with_transactions in [false, true] {
                for is_last_in_slot in [false, true] {
                    let leader = rng.keypair();
                    let entries = entries(&mut rng, count, with_transactions);
                    let shreds = shredder.make_merkle_shreds_from_entries(
                        &leader,
                        &entries,
                        is_last_in_slot,
                        rng.hash(),
                        next_data,
                        next_code,
                        &mut stats,
                    );
                    push(
                        format!(
                            "slot {slot} entries {count} txs {with_transactions} last {is_last_in_slot}"
                        ),
                        leader,
                        shreds,
                        Some(entries.clone()),
                    );
                    if !is_last_in_slot {
                        continue;
                    }
                    // Leaders before Agave 4.5 left room for a retransmitter's signature in
                    // the last erasure batches of a slot; receivers still accept those.
                    let leader = rng.keypair();
                    let (data, code) = shredder.entries_to_resigned_merkle_shreds_for_tests(
                        &leader,
                        &entries,
                        is_last_in_slot,
                        rng.hash(),
                        next_data,
                        next_code,
                    );
                    push(
                        format!("slot {slot} entries {count} txs {with_transactions} resigned"),
                        leader,
                        by_erasure_batch(data, code),
                        Some(entries),
                    );
                }
            }
        }
        if last {
            continue;
        }
        // Data slices at the sizes where the number and kind of erasure batches change.
        let sizes = [
            1,
            capacity - 1,
            capacity,
            capacity + 1,
            batch_resigned - 1,
            batch_resigned,
            batch_resigned + 1,
            batch - 1,
            batch,
            batch + 1,
            batch + batch_resigned,
            batch + batch_resigned + 1,
        ];
        for (k, &size) in sizes.iter().enumerate() {
            // Alternate so each size is shredded both ways across the layouts.
            let is_last_in_slot = (k + layout) % 2 == 0;
            let leader = rng.keypair();
            let data = rng.bytes(size);
            let shreds = shredder
                .make_shreds_from_data_slice(
                    &leader,
                    &data,
                    is_last_in_slot,
                    rng.hash(),
                    next_data,
                    next_code,
                    &mut stats,
                )
                .expect("shred a data slice");
            push(
                format!("slot {slot} data {size} bytes last {is_last_in_slot}"),
                leader,
                shreds,
                None,
            );
        }
    }
    // A retransmitter signs the resigned shreds, as Turbine does.
    let retransmitter = rng.keypair();
    for batch in &mut batches {
        for shred in &mut batch.shreds {
            if agave_layout::is_retransmitter_signed_variant(shred.payload()).unwrap() {
                let mut payload = shred.payload().to_vec();
                let root = agave_layout::get_merkle_root(&payload).unwrap();
                let signature = retransmitter.sign_message(root.as_ref());
                agave_layout::set_retransmitter_signature(&mut payload, &signature).unwrap();
                *shred = agave::Shred::new_from_serialized_shred(payload).unwrap();
            }
        }
    }
    batches
}

/// Representative shreds to corrupt: two of each kind (data or code, resigned or not,
/// last in slot, data complete), from different batches.
pub fn sample(batches: &[Batch]) -> Vec<(&Batch, &agave::Shred)> {
    let mut picked = Vec::new();
    let mut per_kind: HashMap<(bool, bool, bool, bool), usize> = HashMap::new();
    for batch in batches {
        let mut in_batch = HashSet::new();
        for shred in &batch.shreds {
            let resigned = agave_layout::is_retransmitter_signed_variant(shred.payload()).unwrap();
            let kind = (
                shred.is_data(),
                resigned,
                shred.last_in_slot(),
                shred.data_complete(),
            );
            let count = per_kind.entry(kind).or_default();
            if *count < 2 && in_batch.insert(kind) {
                *count += 1;
                picked.push((batch, shred));
            }
        }
    }
    picked
}

/// The batches are made once and shared: shredding is the slow part.
pub fn batches() -> &'static [Batch] {
    static BATCHES: OnceLock<Vec<Batch>> = OnceLock::new();
    BATCHES.get_or_init(make_batches)
}

// ---------------------------------------------------------------------------------------
// Tests.
