//! The whole pipeline, timed.

use super::from_ledger;
use crate::{
    shred::Shred,
    shreds_udp::{
        config::ShredsUdpConfig,
        insert::{insert_shred, DeshredPolicy, ShredInsertOutcome},
        prefilter::decode_udp_datagram,
        receiver::UdpDatagram,
        run::{process_ready_batch, ReadyBatchOutcome},
        state::ShredsUdpState,
    },
};
use solana_entry::entry::Entry;
use solana_hash::Hash;
use solana_keypair::Keypair;
use solana_ledger::shred::{ProcessShredsStats, Shredder};
use std::{sync::Arc, time::Instant};

/// Throughput of the UDP pipeline (decode, insert, deshred) on realistic slots: 20
/// FEC sets of 32 data and 32 coding shreds per slot, data then coding, in order.
///
/// `cargo test -p solana-stream-sdk --features udp --release --lib -- --ignored \
///   --nocapture bench_udp_pipeline`
#[tokio::test]
#[ignore]
async fn bench_udp_pipeline() {
    const SLOTS: u64 = 300;
    let keypair = Keypair::new_from_array([7; 32]);
    let mut stats = ProcessShredsStats::default();

    // ~640 KB of tick entries per slot gives 20 FEC sets of 32 data shreds.
    let entries: Vec<Entry> = (0..13_000)
        .map(|_| Entry::new(&Hash::default(), 1, vec![]))
        .collect();
    let mut datagrams = Vec::new();
    let from: std::net::SocketAddr = "127.0.0.1:8001".parse().unwrap();
    let base = 400_000_000u64;

    for slot in base..base + SLOTS {
        let shredder = Shredder::new(slot, slot - 1, 0, 42).expect("shredder");
        let shreds = shredder.make_merkle_shreds_from_entries(
            &keypair,
            &entries,
            true,
            Hash::default(),
            0,
            0,
            &mut stats,
        );
        let (data, code): (Vec<_>, Vec<_>) = shreds
            .into_iter()
            .map(from_ledger)
            .partition(Shred::is_data);

        for shred in data.into_iter().chain(code) {
            datagrams.push(UdpDatagram {
                payload: shred.payload().as_ref().to_vec(),
                received_at: Instant::now(),
                from,
            });
        }
    }

    let cfg = ShredsUdpConfig::default();
    let policy = DeshredPolicy {
        require_code_match: false,
    };
    let watch_cfg = Arc::new(cfg.watch_config());
    let mut runs = Vec::new();
    let (mut ready, mut entries_out) = (0usize, 0usize);

    for _ in 0..5 {
        let state = ShredsUdpState::new(&cfg);
        (ready, entries_out) = (0, 0);
        let started = std::time::Instant::now();

        for datagram in &datagrams {
            let Some(decoded) = decode_udp_datagram(datagram, &state, &cfg).await else {
                continue;
            };

            if let ShredInsertOutcome::Ready(batch) =
                insert_shred(decoded, datagram, &state, &cfg, &policy).await
            {
                ready += 1;

                if let ReadyBatchOutcome::Entries(n) =
                    process_ready_batch(batch, &state, &cfg, watch_cfg.clone()).await
                {
                    entries_out += n;
                }
            }
        }
        runs.push(started.elapsed().as_nanos() as f64 / datagrams.len() as f64);
    }
    runs.sort_by(f64::total_cmp);
    println!(
        concat!(
            "udp pipeline: {} datagrams ({} slots), 5 runs: ",
            "median {:.0} ns/datagram ({:.0}k datagrams/s), ",
            "min {:.0}, max {:.0}; {} ready batches, {} entries",
        ),
        datagrams.len(),
        SLOTS,
        runs[2],
        1e6 / runs[2],
        runs[0],
        runs[4],
        ready,
        entries_out,
    );

    assert!(entries_out > 0, "the bench decoded no entries");
}
