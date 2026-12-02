# UDP Shreds: Rust receiver and program watcher

Receive raw Solana shreds over UDP, assemble entries, and build program-specific consumers. This is the lower-level path: choose it when you need early signals and are prepared to handle packet loss, out-of-order data, and pre-finalization observations.

**Start elsewhere?** [Compare stream types](../README.md#choose-your-stream) · [Geyser gRPC starter](../client/geyser-rs/README.md) · [Shreds gRPC starter](../client/shreds-rs/README.md)

## Quick start

Use a sender that can forward Solana shreds to your listener's reachable IP and UDP port. The repository does not provide a live UDP feed.

1. Configure `client/shreds-udp-rs/settings.jsonc` (including `bind_addr` and optional watch targets). This file is embedded at build time; rebuild after editing.
2. Supply secrets through environment variables rather than committing them.
3. Run the generic logger, which has no application-specific watch targets unless you set them.

```bash
git clone https://github.com/ValidatorsDAO/solana-stream.git
cd solana-stream
export SOLANA_RPC_ENDPOINT=https://api.mainnet-beta.solana.com
export SHREDS_UDP_FIXED_FEC_FROM=404352000 # mainnet fixed-FEC effective slot
cargo run -p shreds-udp-rs --bin generic_logger
```

To watch your own program instead of all entries:

```bash
GENERIC_WATCH_PROGRAM_IDS=YOUR_PROGRAM_ID \
  cargo run -p shreds-udp-rs --bin generic_logger
```

Point your Shreds sender at the listener's `ip:port`. No packets means no events to decode. The default binary (`cargo run -p shreds-udp-rs`) uses the pump.fun-oriented convenience watcher; use `generic_logger` for a general starting point.

For a standalone project based on the published Rust crate, see [`temp-release/shreds-udp-rs`](../temp-release/shreds-udp-rs/README.md). SDK 5.0.0's `udp` feature does not pull in `solana-ledger`, RocksDB or libclang for consumers.

## Choose a recovery mode

The repository version adds `SHREDS_UDP_RECOVERY_MODE` to the Rust UDP receiver. The published 5.1.0 crate always enables recovery. The switch applies to this receiver only; Shreds gRPC and Yellowstone subscriptions have their own delivery paths.

| What matters to your consumer? | Mode | What happens when data is missing? |
| --- | --- | --- |
| Be the first of several feeds to report a transaction. You can tolerate misses because another feed may report it. | `data-only` | Read received data shreds and assemble complete components. Spend no receive-loop time on Reed–Solomon recovery. If a necessary data shred arrives late, detection may be late; if it never arrives, this feed can miss the transaction. |
| Observe as many transactions as possible from this feed, for alerts, analytics or indexing. | `recover` (default) | Deliver complete components directly. When a component has a gap and enough compatible data and coding shreds arrive, reconstruct the missing data. This can surface a transaction before its delayed data shred, or recover one that would otherwise be missed. Recovery uses CPU on the receive loop and can delay subsequent packets. |

For a latency-sensitive consumer running the workspace example:

```bash
SHREDS_UDP_RECOVERY_MODE=data-only cargo run --release -p shreds-udp-rs --bin generic_logger
```

Set `SHREDS_UDP_RECOVERY_MODE=recover` for the coverage-oriented receiver, or leave it unset to preserve the existing behavior. With either mode, complete received data remains subject to the configured data-shred checks. `require_code_match: true` explicitly requests full FEC verification and requires `recover`. Create a new receiver state to change modes.

For a custom loop, use `ShredsUdpState::from_env(&cfg)?` to read the mode and feature cutovers, or `ShredsUdpState::new_with_recovery_mode(&cfg, validation, RecoveryMode::DataOnly)?` to set them in code. For a high-level application, `run_shreds_udp_with_recovery_mode(cfg, RecoveryMode::DataOnly).await` selects the mode without changing the environment. The existing `new` and `new_with_validation` constructors retain recovery.

**Measuring first observations.** On the same feeds, filters and time interval, keep the earliest callback timestamp per feed per transaction signature on a common clock. Compare how often this receiver wins the race **and** how many distinct signatures it reports out of the union across feeds. Reporting only the times for transactions a receiver saw hides misses. During bursts, also compare p99/p99.9 time to detect healthy transactions immediately after a gap. The best setting depends on your feed's packet loss, arrival order and available CPU. [Measured latency of the following transaction](performance.md#what-a-recovery-costs-the-following-transaction).

## Processing model

```text
UDP datagrams -> decode/prefilter -> FEC batch -> deshred
                                            |-> entries -> watch/detail -> your sink
                                            |-> Alpenglow block marker
```

The components are composable:

- `UdpShredReceiver` binds a UDP socket and receives timestamped datagrams.
- `decode_udp_datagram` performs receive-side prefiltering.
- `insert_shred` with `ShredsUdpState` buffers and assembles FEC batches.
- `deshred_shreds_to_component` distinguishes decoded entries from Alpenglow block markers. Do not pass block markers to transaction watchers.
- `collect_watch_events` processes decoded transactions; customize the watch set with `ProgramWatchConfig`, `watch_config_no_defaults()`, or detailers. Connect the resulting detections to your own sink.

A convenience wrapper, `handle_pumpfun_watcher`, composes the stages with application-specific defaults. For other applications, prefer the modular pipeline.

## Agave v4.5, erasure recovery and activation

The receiver delivers consecutive data through a batch-complete boundary. If data is missing, it can also reconstruct a fixed 32:32 FEC set from 32 distinct data/coding shreds. It checks reconstructed headers, data padding, all coding parity and the committed Merkle tree, including the proofs on the supplied packets. Chained and chained-resigned variants are supported. Data returned from recovery retains the leader signature. Missing retransmitter signatures are zeroed as in Agave. A duplicate cannot count toward the threshold. Fewer than 32 distinct shards cannot repair a missing data shred.

Configure the **first effective shred slot** for the selected cluster. Agave applies shred gates at the first slot of the epoch after the feature account's activation epoch. A validator upgrade or creation of a system-owned account at the feature address does not establish activation. `ShredsUdpState::new_with_validation(cfg, ShredValidation { ... })` is the explicit programmatic interface. `ShredsUdpState::new` reads these optional environment variables. Unset cutovers retain the SDK's earlier packet acceptance rules for historical and mixed streams.

| Environment variable | Feature account | What the receiver checks |
| --- | --- | --- |
| `SHREDS_UDP_FIXED_FEC_FROM` | `fixfecLZYMfkGzwq6NJA11Yw6KYztzXiK9QcL3K78in` | Aligned 32-shred index range, 32 data and 32 coding, completion at position 31. The receiver already checked coding position equality, index bounds, flags, parent offsets and data length. |
| `SHREDS_UDP_PROOF_SIZE_FROM` | `turbzzBJLGMJJikLvgCCJu9e1hTmfxwarrbLndYAsK5` | Merkle height 6. With this height, data-header size is 88–1051 bytes (88–987 for resigned shreds). |
| `SHREDS_UDP_STRICT_FEC_FROM` | `s5o4YoA9zUrw9j4v335ncdG5PpznDBsrgM6CvUGrasA` | Family 1 structural rules and consistency of observed roots, chained roots, variants, slot/version/FEC, parent and partial/empty data placement. The first accepted root owns a given FEC key. |

On 2026-12-02, finalized `getMultipleAccounts` at mainnet slot 476473138 showed the fixed-FEC feature active (activation slot 403920000, effective slot 404352000). The proof-size address remained system-owned and the strict-FEC account was absent. On testnet (slot 471295358) and devnet (slot 528579603), the proof-size feature was active and the strict-FEC account was absent. Recheck the Feature Program owner, the serialized activation slot and the cluster's epoch schedule before setting a cutover. [Anza activation update](https://www.anza.xyz/blog/solana-mainnet-activation-update-agave-v4-5) · [Agave v4.5.0-rc.1 packet filter and cutovers](https://github.com/anza-xyz/agave/blob/a114a93bab6db80ac7964ee8c73af5859f0d26aa/ledger/src/shred/filter.rs) · [Agave FEC rules](https://github.com/anza-xyz/agave/blob/a114a93bab6db80ac7964ee8c73af5859f0d26aa/ledger/src/shred/merkle.rs) · [SIMD-0504](https://github.com/solana-foundation/solana-improvement-documents/blob/main/proposals/0504-stricter-shred-validation.md)

**Observation latency.** With the default `require_code_match: false`, complete data can be delivered before receiving any coding shred. A directly available component takes priority over Reed–Solomon work. This cannot attest to unseen coding parity, the slot leader, voting validity or finality. With `require_code_match: true`, every delivered FEC passes the full reconstruction checks, including recomputing parity when all data arrived. This explicit policy is usable ahead of activation. A state retains the first insertion policy; create a fresh state to switch policies. A failed mixed-shard check can be retried once when all data arrives, retaining all received parity for the check. For offline validation of a fixed FEC, use `shred::recover_fec_set` on 32–64 distinct authenticated shreds. For individual sanitized shreds, `Shred::check_simd0504()` checks Family 1 structure. Both APIs leave slot leader lookup and authentication to the caller.

**Reordering and retention.** Multiple components can become available when repair supplies an earlier end marker. After handling a `Ready` result, drain `state.next_ready_segment(slot, version)` until it returns `None`. The built-in watcher and workspace UDP clients do this before waiting for another datagram. An independently complete later segment can pass an older gap, so observations are best effort. Buffers evict the oldest keys beyond 128 slots, 2048 FEC keys, 256 slot/version keys, or approximately 65,536 packet references per table. Completion, suppression and warning histories each cap at 131,072 marks. At capacity, old entries can be evicted before their TTL. Set a trusted slot window when ingesting untrusted slots.

## Minimal receiver

The following examples were moved from the root README; they demonstrate two integration styles.

### Convenience API

```rust
use solana_stream_sdk::shreds_udp::{ShredsUdpConfig, ShredsUdpState, DeshredPolicy, handle_pumpfun_watcher};
use solana_stream_sdk::UdpShredReceiver;
use std::sync::Arc;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let cfg = ShredsUdpConfig::from_env(); // reads SHREDS_UDP_CONFIG jsonc too
    let mut receiver = UdpShredReceiver::bind(&cfg.bind_addr, None).await?;
    let policy = DeshredPolicy { require_code_match: cfg.require_code_match };
    let watch_cfg = Arc::new(cfg.watch_config());
    let state = ShredsUdpState::from_env(&cfg)?;
    loop {
        handle_pumpfun_watcher(&mut receiver, &state, &cfg, policy, watch_cfg.clone()).await?;
    }
}
```

### Modular API with custom watch targets

```rust
use solana_stream_sdk::shreds_udp::{
    collect_watch_events, decode_udp_datagram, deshred_shreds_to_component, insert_shred,
    DeshredPolicy, ShredInsertOutcome, ShredsUdpConfig, ShredsUdpState,
};
use solana_stream_sdk::txn::{ProgramWatchConfig, SplTokenMintFinder};
use solana_stream_sdk::{BlockComponentPayload, UdpShredReceiver};
use std::sync::Arc;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let cfg = ShredsUdpConfig::from_env();
    let mut receiver = UdpShredReceiver::bind(&cfg.bind_addr, None).await?;
    let policy = DeshredPolicy { require_code_match: cfg.require_code_match };
    let state = ShredsUdpState::from_env(&cfg)?;
    let watch_cfg = Arc::new(
        ProgramWatchConfig::new(vec![], vec![]) // define your own watch set
            .with_mint_finder(Arc::new(SplTokenMintFinder))
            .with_detailers(Vec::new()),
    );

    loop {
        let datagram = receiver.recv_raw().await?;
        if let Some(decoded) = decode_udp_datagram(&datagram, &state, &cfg).await {
            if let ShredInsertOutcome::Ready(ready) =
                insert_shred(decoded, &datagram, &state, &cfg, &policy).await
            {
                let (slot, version) = (ready.key.slot, ready.key.version);
                let mut next = Some(ready);
                while let Some(ready) = next {
                    match deshred_shreds_to_component(&ready.shreds) {
                        Ok(BlockComponentPayload::Entries(entries)) => {
                            let txs: Vec<_> =
                                entries.iter().flat_map(|e| e.transactions.iter()).collect();
                            let _hits = collect_watch_events(slot, &txs, watch_cfg.as_ref(), 0);
                            state.complete_segment(&ready).await;
                        }
                        Ok(BlockComponentPayload::BlockMarker { kind, .. }) => {
                            println!("slot {slot} block marker {kind:?}");
                            state.complete_segment(&ready).await;
                        }
                        Err(_) => state.suppress_segment(&ready).await,
                    }
                    next = state.next_ready_segment(slot, version).await;
                }
            }
        }
    }
}
```

## Configuration and log output

The sample's `settings.jsonc` controls the bind address, logging, FEC validation policy, slot windows, watched program IDs and authorities, token programs, and optional thresholds. Keep RPC credentials in environment variables.

The generic logger can be customized with `GENERIC_WATCH_PROGRAM_IDS` and `GENERIC_WATCH_AUTHORITIES`. Optional logging flags include `SHREDS_UDP_LOG_*` and the latency tracker (`SHREDS_UDP_ENABLE_LATENCY=1`).

The pump.fun-oriented sample uses these log symbols: `🎯` program match, `🐣` authority match/create, `🟢` buy, `🔻` sell, `🪙` other and `❓` incomplete or unknown amount. SOL amounts in these logs are instruction limits, **not confirmed execution fills**. Vote traffic is skipped by default.

## Operational caveats

- **Pre-finalization:** Observations may include failed transactions; packets can arrive out of order or be lost. Do not treat UDP receipt as proof of finalized execution.
- **Leader signatures:** The SDK's standard UDP receive loop, including these samples, does **not automatically verify** that a shred was signed by the slot leader. SDK 5.0.0 exposes `shred::wire::verify_shred`. Obtain the slot leader from a trusted leader schedule and validate each packet in your own receive loop when authenticity matters. See [leader-signature guidance](migration-v5.md#leader-signatures).
- **Alpenglow:** `deshred_shreds_to_component` returns either entries or a block marker. The older `deshred_shreds_to_entries` returns an empty vector for markers and cannot report their kind. See [Alpenglow changes](alpenglow.md).
- **Transaction v1:** Use a compatible decoder (SDK 2.0+). Invalid message-version, unexpected EOF, or alias-encoding errors often indicate a codec mismatch. Packet lengths around 1203/1228 bytes can be normal Merkle shreds; they do not alone prove truncation. See [Transaction v1](transaction-v1.md).
- **Verification and throughput:** Keep receive-side work small and downstream queues bounded. UDP transport does not guarantee delivery.

## Source and further reading

[UDP sample README](../client/shreds-udp-rs/README.md) · [Standalone starter](../temp-release/shreds-udp-rs/README.md) · [Rust 5.0 migration](migration-v5.md) · [SDK crate](../crate/solana-stream-sdk/README.md)

### Optional block-time latency monitor

With `enable_latency_monitor`, the SDK samples the wall-clock observation time of the first data shred accepted for insertion in each slot. A rolling set of 128 distinct observed slots suppresses duplicates and reordered shreds. SDK sampling admits up to 128 pending slots and skips new samples while full. The previous monitor retained a timestamp and placeholder string for every data shred. The public `TransactionsBySlot` map still accepts application-supplied timestamps. The monitor reports each fresh timestamp present when a slot's block time arrives.

Every 420 ms after the previous poll finishes, the monitor expires samples older than 60 seconds and selects up to four slots in round-robin order for block-time lookup. It retries pending slots on later polls. At most two RPC lookups run concurrently per shared block-time cache. The adjusted latency uses the local observation time minus the estimated block time (one-second resolution), subtracts 500 ms and clamps at zero. The moving average covers the latest 420 reported samples. This metric includes clock offset and block-time estimation. Measure receipt-to-decode latency separately with a monotonic clock.
