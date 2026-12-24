//! Shreds made from an input, in the order a receiver may see them.

use std::{net::Ipv4Addr, time::Instant};

use solana_hash::Hash;
use solana_keypair::Keypair;
use solana_ledger::shred::{ProcessShredsStats, Shredder};
use solana_stream_bench::messages;
use solana_stream_sdk::{
    decode_entries, deshred_shreds_to_entries,
    shreds_udp::{
        decode_udp_datagram, insert_shred, DeshredPolicy, ShredInsertOutcome, ShredsUdpConfig,
        ShredsUdpState,
    },
    UdpDatagram,
};

const SLOT: u64 = 1_000;

#[derive(Clone, Copy, Debug)]
pub enum Delivery {
    /// As the leader made them: 32 data shreds, then the 32 coding shreds of the same set.
    Ordered,
    /// Each shred is up to 63 places away from its turn, so neighbouring sets mix.
    Reordered,
    /// Reordered, and one shred in five never arrives.
    Lossy,
}

impl Delivery {
    #[allow(dead_code)] // Not every target that has this file goes through all of them.
    pub const ALL: [Self; 3] = [Self::Ordered, Self::Reordered, Self::Lossy];
}

/// SplitMix64: the same sequence on every machine, for a fixed seed.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % limit
    }
}

/// The datagrams of one slot that carries the messages of an input, signed with a fixed key.
/// A real leader's shreds are laid out in the same way; where its batches begin is unknown.
pub fn datagrams(input: &[u8], delivery: Delivery) -> Vec<UdpDatagram> {
    let leader = Keypair::new_from_array([7; 32]);
    let shredder = Shredder::new(SLOT, SLOT - 1, 0, 1).unwrap();
    let mut messages = messages(input).peekable();
    let (mut root, mut next_data, mut next_code) = (Hash::default(), 0, 0);
    let mut shreds = Vec::new();
    while let Some(message) = messages.next() {
        let made: Vec<_> = shredder
            .make_merkle_shreds_from_entries(
                &leader,
                &decode_entries(message).unwrap(),
                messages.peek().is_none(),
                root,
                next_data,
                next_code,
                &mut ProcessShredsStats::default(),
            )
            .into_iter()
            .collect();
        root = made.last().unwrap().merkle_root().unwrap();
        for shred in &made {
            let next = if shred.is_data() {
                &mut next_data
            } else {
                &mut next_code
            };
            *next = shred.index() + 1;
        }
        shreds.extend(made);
    }
    let mut random = Random(1);
    let mut order: Vec<_> = (0..shreds.len() as u64).collect();
    if !matches!(delivery, Delivery::Ordered) {
        order.sort_by_cached_key(|turn| turn + random.below(64));
    }
    if matches!(delivery, Delivery::Lossy) {
        order.retain(|_| random.below(5) > 0);
    }
    order
        .into_iter()
        .map(|turn| UdpDatagram {
            payload: shreds[turn as usize].payload().to_vec(),
            received_at: Instant::now(),
            from: (Ipv4Addr::LOCALHOST, 8001).into(),
        })
        .collect()
}

/// What a receiver of the SDK does with the datagrams after the socket: check and keep each
/// shred, repair what is missing, and decode the entries. Returns the number of transactions.
pub async fn receive(datagrams: &[UdpDatagram]) -> usize {
    let cfg = ShredsUdpConfig::default();
    let state = ShredsUdpState::new(&cfg);
    let policy = DeshredPolicy {
        require_code_match: false,
    };
    let mut transactions = 0;
    for datagram in datagrams {
        let Some(decoded) = decode_udp_datagram(datagram, &state, &cfg).await else {
            continue;
        };
        let ShredInsertOutcome::Ready(mut ready) =
            insert_shred(decoded, datagram, &state, &cfg, &policy).await
        else {
            continue;
        };
        loop {
            let entries = deshred_shreds_to_entries(&ready.shreds).unwrap();
            transactions += entries.iter().map(|e| e.transactions.len()).sum::<usize>();
            state.complete_segment(&ready).await;
            let Some(next) = state
                .next_ready_segment(ready.key.slot, ready.key.version)
                .await
            else {
                break;
            };
            ready = next;
        }
    }
    transactions
}
