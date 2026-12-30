//! Replays signed local-validator shreds. Run the latency comparison with
//! `cargo test --release -p solana-stream-sdk --features udp --test udp_recovery_modes -- --ignored --nocapture`.
#![cfg(feature = "udp")]

use flate2::read::GzDecoder;
use solana_stream_sdk::{
    shred::{Shred, CODE_SHRED_PAYLOAD_SIZE, DATA_SHRED_PAYLOAD_SIZE},
    shreds_udp::{
        decode_udp_datagram, deshred_shreds_to_component, insert_shred, DeshredPolicy,
        RecoveryMode, ShredInsertOutcome, ShredValidation, ShredsUdpConfig, ShredsUdpState,
        UdpDatagram,
    },
    BlockComponentPayload, UdpShredReceiver, VersionedTransaction,
};
use std::{
    io::Read,
    time::{Duration, Instant},
};
use tokio::net::UdpSocket;

const SLOT_34: &[u8] = include_bytes!("fixtures/agave-4.4.2-slot34.gz");
const SLOT_1: &[u8] = include_bytes!("fixtures/agave-4.5.0-rc.1-slot1-fec0.gz");

// Each FEC in the blockstore capture is 32 original data shreds followed by 32 coding shreds.
fn capture(gzip: &[u8]) -> Vec<UdpDatagram> {
    let mut bytes = Vec::new();
    GzDecoder::new(gzip).read_to_end(&mut bytes).unwrap();
    let fec_len = 32 * (DATA_SHRED_PAYLOAD_SIZE + CODE_SHRED_PAYLOAD_SIZE);
    assert_eq!(bytes.len() % fec_len, 0);
    let from = "127.0.0.1:8001".parse().unwrap();
    bytes
        .chunks_exact(fec_len)
        .flat_map(|fec| {
            let (data, parity) = fec.split_at(32 * DATA_SHRED_PAYLOAD_SIZE);
            data.as_chunks::<DATA_SHRED_PAYLOAD_SIZE>()
                .0
                .iter()
                .map(|s| s.as_slice())
                .chain(
                    parity
                        .as_chunks::<CODE_SHRED_PAYLOAD_SIZE>()
                        .0
                        .iter()
                        .map(|s| s.as_slice()),
                )
        })
        .map(|payload| UdpDatagram {
            from,
            received_at: Instant::now(),
            payload: payload.to_vec(),
        })
        .collect()
}

fn state(cfg: &ShredsUdpConfig, mode: RecoveryMode) -> ShredsUdpState {
    ShredsUdpState::new_with_recovery_mode(cfg, ShredValidation::default(), mode).unwrap()
}

// Timestamp at decoded component availability, before cleanup or test assertions.
async fn observe(
    state: &ShredsUdpState,
    cfg: &ShredsUdpConfig,
    datagram: &UdpDatagram,
) -> Option<(Instant, BlockComponentPayload)> {
    let decoded = decode_udp_datagram(datagram, state, cfg).await?;
    let policy = DeshredPolicy {
        require_code_match: false,
    };
    let ShredInsertOutcome::Ready(batch) =
        insert_shred(decoded, datagram, state, cfg, &policy).await
    else {
        return None;
    };
    let payload = deshred_shreds_to_component(&batch.shreds).unwrap();
    let timestamp = Instant::now();
    state.complete_segment(&batch).await;
    Some((timestamp, payload))
}

fn transactions(component: BlockComponentPayload) -> Vec<VersionedTransaction> {
    match component {
        BlockComponentPayload::Entries(entries) => {
            entries.into_iter().flat_map(|e| e.transactions).collect()
        }
        BlockComponentPayload::BlockMarker { .. } => Vec::new(),
    }
}

fn expected_transaction(slot_34: &[UdpDatagram]) -> VersionedTransaction {
    let shreds = slot_34[64..96]
        .iter()
        .map(|d| Shred::new_from_serialized_shred(d.payload.as_slice()).unwrap())
        .collect::<Vec<_>>();
    let mut txs = transactions(deshred_shreds_to_component(&shreds).unwrap());
    assert_eq!(txs.len(), 1);
    txs.pop().unwrap()
}

#[tokio::test]
async fn modes_preserve_direct_transactions_and_differ_only_when_data_is_missing() {
    let inputs = capture(SLOT_34);
    let expected = expected_transaction(&inputs);
    let cfg = ShredsUdpConfig::default();
    for mode in [RecoveryMode::DataOnly, RecoveryMode::Recover] {
        let missing: Vec<_> = (4..32).rev().chain([8, 32, 33, 34, 35]).collect();
        for (name, order) in [
            ("ordered", (0..64).collect()),
            (
                "reordered with duplicate",
                (0..32).rev().chain([5]).collect(),
            ),
            ("loss", missing.clone()),
            (
                "originals arrive late",
                missing.into_iter().chain(0..4).collect(),
            ),
        ] {
            let state = state(&cfg, mode);
            let mut observed = Vec::new();
            for fec in inputs.as_chunks::<64>().0 {
                for &index in &order {
                    if let Some((_, payload)) = observe(&state, &cfg, &fec[index]).await {
                        for tx in transactions(payload) {
                            if name == "originals arrive late" {
                                // Recovery can also deliver the *same* transaction earlier
                                // when parity precedes the final missing originals.
                                let ready_index = match mode {
                                    RecoveryMode::DataOnly => 3,
                                    RecoveryMode::Recover => 35,
                                };
                                assert_eq!(index, ready_index, "{mode:?}");
                            }
                            observed.push(tx);
                        }
                    }
                }
            }
            if name == "loss" && mode == RecoveryMode::DataOnly {
                assert!(observed.is_empty());
            } else {
                assert_eq!(
                    observed.as_slice(),
                    std::slice::from_ref(&expected),
                    "{mode:?} {name}"
                );
            }
        }
    }
}

struct Burst {
    cfg: ShredsUdpConfig,
    damaged: Vec<UdpDatagram>,
    healthy: Vec<UdpDatagram>,
    expected: VersionedTransaction,
    sender: UdpSocket,
    receiver: UdpShredReceiver,
}

impl Burst {
    async fn new() -> Self {
        let healthy = capture(SLOT_34);
        Self {
            cfg: ShredsUdpConfig::default(),
            damaged: capture(SLOT_1),
            expected: expected_transaction(&healthy),
            healthy,
            sender: UdpSocket::bind("127.0.0.1:0").await.unwrap(),
            receiver: UdpShredReceiver::bind("127.0.0.1:0", None).await.unwrap(),
        }
    }

    async fn replay(&mut self, mode: RecoveryMode, repair_trigger: bool) -> Duration {
        let state = state(&self.cfg, mode);
        // Prime a damaged block-header set with 28 data + 3 coding shreds, and
        // a separate healthy slot one data shred short of its signed transaction.
        for raw in self.damaged[4..35]
            .iter()
            .chain(&self.healthy[..32])
            .chain(&self.healthy[64..95])
        {
            if let Some((_, payload)) = observe(&state, &self.cfg, raw).await {
                assert!(transactions(payload).is_empty());
            }
        }
        let addr = self.receiver.local_addr().unwrap();
        let first = if repair_trigger { 35 } else { 4 };
        self.sender
            .send_to(&self.damaged[first].payload, addr)
            .await
            .unwrap();
        let sent = Instant::now();
        self.sender
            .send_to(&self.healthy[95].payload, addr)
            .await
            .unwrap();
        // Both datagrams are queued on loopback before the one receive loop
        // starts; measure the *following* transaction including its queue wait.
        let prior = self.receiver.recv_raw().await.unwrap();
        let result = observe(&state, &self.cfg, &prior).await;

        assert_eq!(
            matches!(result, Some((_, BlockComponentPayload::BlockMarker { .. }))),
            repair_trigger && mode == RecoveryMode::Recover
        );
        let last = self.receiver.recv_raw().await.unwrap();
        let (ready, payload) = observe(&state, &self.cfg, &last)
            .await
            .expect("healthy transaction");
        assert_eq!(
            transactions(payload).as_slice(),
            std::slice::from_ref(&self.expected)
        );
        ready.duration_since(sent)
    }
}

#[tokio::test]
async fn queued_healthy_transaction_arrives_after_a_gap_in_both_modes() {
    let mut burst = Burst::new().await;
    for mode in [RecoveryMode::Recover, RecoveryMode::DataOnly] {
        for trigger in [false, true] {
            tokio::time::timeout(Duration::from_secs(5), burst.replay(mode, trigger))
                .await
                .unwrap();
        }
    }
}

#[tokio::test]
#[ignore]
async fn following_transaction_latency() {
    let mut burst = Burst::new().await;
    const SAMPLES: usize = 2048;
    const WARMUP: usize = 64;
    let cases = [
        (RecoveryMode::Recover, true),
        (RecoveryMode::DataOnly, true),
        (RecoveryMode::Recover, false),
        (RecoveryMode::DataOnly, false),
    ];
    let mut samples = cases.map(|_| Vec::with_capacity(SAMPLES));
    for trial in 0..SAMPLES + WARMUP {
        // Rotate the four cases to distribute drift across the modes and controls.
        for offset in 0..cases.len() {
            let i = (trial + offset) % cases.len();
            let (mode, trigger) = cases[i];
            let elapsed = tokio::time::timeout(Duration::from_secs(5), burst.replay(mode, trigger))
                .await
                .unwrap();

            if trial >= WARMUP {
                samples[i].push(elapsed.as_nanos());
            }
        }
    }
    for ((mode, trigger), mut ns) in cases.into_iter().zip(samples) {
        ns.sort_unstable();
        let quantiles = [500, 950, 990, 999].map(|p| ns[(ns.len() * p).div_ceil(1000) - 1]);
        println!(
            "mode={mode:?} preceding={} \
             healthy_send_to_decode_ns(p50,p95,p99,p99.9)={quantiles:?} \
             healthy_delivered={SAMPLES}/{SAMPLES}",
            if trigger {
                "repair-threshold"
            } else {
                "duplicate-control"
            }
        );
    }
}
