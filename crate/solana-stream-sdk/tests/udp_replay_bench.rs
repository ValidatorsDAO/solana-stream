//! Run as its own test binary, in release, with --ignored --nocapture.
//! This harness uses public SDK 5.0.0 entry points, so the same file can be
//! copied to the baseline checkout. All inputs are produced before timing.
#![cfg(feature = "udp")]

use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::{Duration, Instant},
};

use solana_entry::entry::Entry;
use solana_hash::Hash;
use solana_keypair::Keypair;
use solana_ledger::shred::{ProcessShredsStats, ReedSolomonCache, Shredder};
use solana_message::{Message, VersionedMessage};
use solana_signer::Signer;
use solana_stream_sdk::{
    shreds_udp::{
        decode_udp_datagram, deshred_shreds_to_component, insert_shred, DeshredPolicy,
        ShredInsertOutcome, ShredsUdpConfig, ShredsUdpState, UdpDatagram,
    },
    BlockComponentPayload, UdpShredReceiver,
};
use solana_transaction::versioned::VersionedTransaction;

struct CountingSystem;
static ALLOCS: AtomicU64 = AtomicU64::new(0);
#[global_allocator]
static ALLOCATOR: CountingSystem = CountingSystem;

// Test-only instrumentation. Forward every allocation operation, unchanged, to
// System. The counter has no allocation or synchronization dependency.
unsafe impl GlobalAlloc for CountingSystem {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Relaxed);
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Relaxed);
        unsafe { System.realloc(ptr, layout, size) }
    }
}

fn slots(n: u64) -> Vec<Vec<UdpDatagram>> {
    let signer = Keypair::new_from_array([7; 32]);
    let tx = VersionedTransaction::try_new(
        VersionedMessage::Legacy(Message::new(&[], Some(&signer.pubkey()))),
        &[&signer],
    )
    .unwrap();
    let entries = [Entry::new(&Hash::default(), 1, vec![tx])];
    let cache = ReedSolomonCache::default();
    let mut stats = ProcessShredsStats::default();
    (1..=n)
        .map(|slot| {
            let agave = Shredder::new(slot, slot - 1, 0, 42).unwrap();
            let mut shreds = agave.make_merkle_shreds_from_entries(
                &signer,
                &entries,
                true,
                Hash::default(),
                0,
                0,
                &cache,
                &mut stats,
            );
            shreds.sort_by_key(|s| (s.is_code(), s.index()));
            shreds
                .into_iter()
                .map(|s| UdpDatagram {
                    payload: s.payload().to_vec(),
                    received_at: Instant::now(),
                    from: "127.0.0.1:8001".parse().unwrap(),
                })
                .collect()
        })
        .collect()
}

async fn process(raw: &UdpDatagram, cfg: &ShredsUdpConfig, state: &ShredsUdpState) -> usize {
    let decoded = decode_udp_datagram(raw, state, cfg)
        .await
        .expect("Agave datagram");
    let policy = DeshredPolicy {
        require_code_match: false,
    };
    if let ShredInsertOutcome::Ready(batch) = insert_shred(decoded, raw, state, cfg, &policy).await
    {
        let BlockComponentPayload::Entries(entries) =
            deshred_shreds_to_component(&batch.shreds).unwrap()
        else {
            panic!("expected transactions")
        };
        state.remove_batch(&batch.key).await;
        state.mark_completed(batch.key).await;
        return entries.iter().map(|e| e.transactions.len()).sum();
    }
    0
}

fn percentiles(mut ns: Vec<u64>) -> [u64; 4] {
    ns.sort_unstable();
    [500, 950, 990, 999].map(|p| ns[(ns.len() * p).div_ceil(1000) - 1])
}

#[tokio::test]
#[ignore]
async fn udp_replay() {
    let inputs = slots(128);
    let cfg = ShredsUdpConfig::default();
    const ROUNDS: usize = 7;
    // The final case includes 4 missing data packets, reordered survivors,
    // a duplicate and enough valid parity to repair all omissions.
    for (name, order) in [
        ("ordered", (0..64).collect::<Vec<_>>()),
        (
            "loss-duplicate-reorder",
            (4..32).rev().chain([8, 32, 33, 34, 35]).collect(),
        ),
    ] {
        let count = inputs.len() * order.len();
        let mut costs = Vec::new();
        let mut times = Vec::with_capacity(ROUNDS * count);
        let mut allocations = Vec::new();
        let mut output = 0;
        for round in 0..=ROUNDS {
            let state = ShredsUdpState::new(&cfg);
            let mut observed = 0;
            let before = ALLOCS.load(Relaxed);
            let start = Instant::now();
            for batch in &inputs {
                for &index in &order {
                    let t = Instant::now();
                    observed += process(&batch[index], &cfg, &state).await;
                    if round > 0 {
                        times.push(t.elapsed().as_nanos() as u64);
                    }
                }
            }
            if round > 0 {
                let elapsed = start.elapsed().as_nanos() as u64;
                let allocated = ALLOCS.load(Relaxed) - before;
                costs.push(elapsed);
                allocations.push(allocated);
            }
            output = observed;
        }
        costs.sort_unstable();
        allocations.sort_unstable();
        println!("{name}: {:.0} datagrams/s; packet-to-decoded-result ns {:?} (p50/p95/p99/p99.9); {:.2} allocations/datagram; {output}/{} transactions per run",count as f64*1e9/costs[ROUNDS/2] as f64,percentiles(times),allocations[ROUNDS/2] as f64/count as f64,inputs.len());
        if name == "ordered" {
            assert_eq!(output, inputs.len());
        }
    }
    let sender = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut receiver = UdpShredReceiver::bind("127.0.0.1:0", None).await.unwrap();
    let addr = receiver.local_addr().unwrap();
    let mut durations = Vec::new();
    for _ in 0..ROUNDS {
        let state = ShredsUdpState::new(&cfg);
        for batch in &inputs {
            let start = Instant::now();
            let mut observed = 0;
            for burst in batch[..32].chunks(4) {
                for datagram in burst {
                    sender.send_to(&datagram.payload, addr).await.unwrap();
                }
                for _ in burst {
                    let raw = tokio::time::timeout(Duration::from_secs(2), receiver.recv_raw())
                        .await
                        .unwrap()
                        .unwrap();
                    observed += process(&raw, &cfg, &state).await;
                }
            }
            assert_eq!(observed, 1);
            durations.push(start.elapsed().as_nanos() as u64);
        }
    }
    println!("loopback first send to transaction (4-packet bursts), ns {:?} (p50/p95/p99/p99.9); {} transactions",percentiles(durations),ROUNDS*inputs.len());
}
