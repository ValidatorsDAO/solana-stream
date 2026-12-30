//! Run this test binary in release mode with `--ignored --nocapture`. The
//! baseline SDK 5.0.0 supports all entry points used here. Copy the file and
//! its fixture to that checkout to compare the same local-validator traffic.
#![cfg(feature = "udp")]

use std::{
    alloc::{GlobalAlloc, Layout, System},
    io::Read,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::{Duration, Instant},
};

use solana_stream_sdk::{
    shreds_udp::{
        decode_udp_datagram, deshred_shreds_to_component, insert_shred, DeshredPolicy,
        ShredInsertOutcome, ShredsUdpConfig, ShredsUdpState, UdpDatagram,
    },
    BlockComponentPayload, UdpShredReceiver,
};

struct CountingSystem;
static ALLOCS: AtomicU64 = AtomicU64::new(0);
#[global_allocator]
static ALLOCATOR: CountingSystem = CountingSystem;

// Benchmark-only: forward the same pointers, sizes and layouts unchanged.
// Counting does not allocate and the current-thread runtime has one consumer.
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

fn capture() -> Vec<UdpDatagram> {
    // Agave v4.4.2 local test validator, slot 34. Consecutive FEC sets 0
    // and 32 each contain 32 data followed by 32 code blockstore payloads.
    // SHA-256 of the uncompressed capture:
    // 4048d55133b548ec209ca7a1fbfda53d7f2e37acb959274beb7924bea3151a9f.
    use solana_stream_sdk::shred::{CODE_SHRED_PAYLOAD_SIZE as C, DATA_SHRED_PAYLOAD_SIZE as D};
    let mut raw = Vec::new();
    flate2::read::GzDecoder::new(include_bytes!("fixtures/agave-4.4.2-slot34.gz").as_slice())
        .read_to_end(&mut raw)
        .unwrap();
    assert_eq!(raw.len(), 64 * (D + C));
    let from = "127.0.0.1:8001".parse().unwrap();
    raw.as_chunks::<{ 32 * (D + C) }>()
        .0
        .iter()
        .flat_map(|fec| {
            let (data, code) = fec.split_at(32 * D);
            data.as_chunks::<D>()
                .0
                .iter()
                .map(|s| s.as_slice())
                .chain(code.as_chunks::<C>().0.iter().map(|s| s.as_slice()))
                .map(|packet| UdpDatagram {
                    payload: packet.to_vec(),
                    received_at: Instant::now(),
                    from,
                })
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
        let n = match deshred_shreds_to_component(&batch.shreds).unwrap() {
            BlockComponentPayload::Entries(entries) => {
                entries.iter().map(|e| e.transactions.len()).sum()
            }
            BlockComponentPayload::BlockMarker { .. } => 0,
        };
        state.remove_batch(&batch.key).await;
        state.mark_completed(batch.key).await;
        n
    } else {
        0
    }
}

fn percentiles(mut ns: Vec<u64>) -> [u64; 4] {
    ns.sort_unstable();
    [500, 950, 990, 999].map(|p| ns[(ns.len() * p).div_ceil(1000) - 1])
}

#[tokio::test]
#[ignore]
async fn udp_replay() {
    let inputs = capture();
    let cfg = ShredsUdpConfig::default();
    const ROUNDS: usize = 7;
    const REPLAYS: usize = 128;
    for (name, order) in [
        ("ordered", (0..64).collect::<Vec<_>>()),
        (
            "loss-duplicate-reorder",
            (4..32).rev().chain([8, 32, 33, 34, 35]).collect(),
        ),
    ] {
        let count = REPLAYS * 2 * order.len();
        let mut costs = Vec::new();
        let mut times = Vec::with_capacity(ROUNDS * count);
        let mut allocations = Vec::new();
        let mut output = 0;
        for round in 0..=ROUNDS {
            let mut observed = 0;
            let mut elapsed = 0u64;
            let mut allocated = 0;
            for _ in 0..REPLAYS {
                // Use a fresh state since every repetition has identical signed slot/index fields.
                let state = ShredsUdpState::new(&cfg);
                let before = ALLOCS.load(Relaxed);
                let start = Instant::now();
                for fec in inputs.as_chunks::<64>().0 {
                    for &index in &order {
                        let t = Instant::now();
                        observed += process(&fec[index], &cfg, &state).await;
                        if round > 0 {
                            times.push(t.elapsed().as_nanos() as u64);
                        }
                    }
                }
                elapsed += start.elapsed().as_nanos() as u64;
                allocated += ALLOCS.load(Relaxed) - before;
            }

            if round > 0 {
                costs.push(elapsed);
                allocations.push(allocated);
            }
            output = observed;
        }
        costs.sort_unstable();
        allocations.sort_unstable();
        println!(
            "{name}: {:.0} datagrams/s; packet-to-decoded-result ns {:?} \
             (p50/p95/p99/p99.9); {:.2} allocations/datagram; \
             {output} transactions per {REPLAYS} replays",
            count as f64 * 1e9 / costs[ROUNDS / 2] as f64,
            percentiles(times),
            allocations[ROUNDS / 2] as f64 / count as f64,
        );
        if name == "ordered" {
            assert!(output >= REPLAYS);
        }
    }

    let sender = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut receiver = UdpShredReceiver::bind("127.0.0.1:0", None).await.unwrap();
    let addr = receiver.local_addr().unwrap();
    let mut durations = Vec::new();
    for _ in 0..ROUNDS * REPLAYS {
        let state = ShredsUdpState::new(&cfg);
        let start = Instant::now();
        let mut detected = false;
        for fec in inputs.as_chunks::<64>().0 {
            for burst in fec[..32].chunks(4) {
                for datagram in burst {
                    sender.send_to(&datagram.payload, addr).await.unwrap();
                }

                for _ in burst {
                    let raw = tokio::time::timeout(Duration::from_secs(2), receiver.recv_raw())
                        .await
                        .unwrap()
                        .unwrap();
                    if process(&raw, &cfg, &state).await > 0 && !detected {
                        durations.push(start.elapsed().as_nanos() as u64);
                        detected = true;
                    }
                }
            }
        }

        assert!(detected);
    }
    println!(
        "loopback first send to first transaction (4-packet bursts), \
         ns {:?} (p50/p95/p99/p99.9); {} successful replays",
        percentiles(durations),
        ROUNDS * REPLAYS,
    );
}
