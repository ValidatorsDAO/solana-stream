//! The built-in receiver.

use super::{
    config::ShredsUdpConfig,
    deshred::deshred_shreds_to_component,
    fec_batch::BatchStatus,
    insert::{insert_shred, DeshredPolicy, ShredInsertOutcome, ShredReadyBatch},
    latency::latency_monitor_task,
    prefilter::decode_udp_datagram,
    receiver::UdpShredReceiver,
    state::{RecoveryMode, ShredValidation, ShredsUdpState},
    watch::log_watch_events,
};
use crate::{
    block_marker::{BlockComponentPayload, BlockMarkerKind},
    txn::{first_signatures, ProgramWatchConfig},
};
use chrono::Utc;
use log::{error, info};
use solana_entry::block_component::{VersionedBlockMarker, VersionedUpdateParent};
use solana_transaction::versioned::VersionedTransaction;
use std::sync::Arc;

pub async fn run_shreds_udp(
    cfg: ShredsUdpConfig,
) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    run_shreds_udp_with_recovery_mode(cfg, RecoveryMode::from_env()?).await
}

/// Run the built-in UDP consumer with an explicit recovery mode.
/// Validation gate cutovers are read from the environment.
pub async fn run_shreds_udp_with_recovery_mode(
    cfg: ShredsUdpConfig,
    mode: RecoveryMode,
) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let state = ShredsUdpState::new_with_recovery_mode(&cfg, ShredValidation::from_env(), mode)?;
    let mut receiver = UdpShredReceiver::bind(&cfg.bind_addr, None).await?;
    let local_addr = receiver.local_addr()?;
    info!(
        "Listening for UDP shreds on {} (recovery mode {:?})",
        local_addr, mode
    );
    info!("Ensure the sender targets this ip:port.");

    let watch_cfg = Arc::new(cfg.watch_config());
    let policy = DeshredPolicy {
        require_code_match: cfg.require_code_match,
    };

    let latency_handle = if cfg.enable_latency_monitor {
        if let (Some(cache), Some(txs)) = (state.block_time_cache(), state.transactions_by_slot()) {
            Some(tokio::spawn(async move {
                latency_monitor_task(cache, txs).await;
            }))
        } else {
            None
        }
    } else {
        None
    };

    let receive_handle = {
        let watch_cfg = watch_cfg.clone();
        let cfg = cfg.clone();
        let state = state.clone();
        tokio::spawn(async move {
            loop {
                if let Err(e) =
                    handle_pumpfun_watcher(&mut receiver, &state, &cfg, policy, watch_cfg.clone())
                        .await
                {
                    error!("UDP handling error: {:?}", e);
                }
            }
        })
    };

    if let Some(latency_handle) = latency_handle {
        tokio::try_join!(latency_handle, receive_handle)
            .map_err(Box::<dyn std::error::Error + Send + Sync>::from)?;
    } else {
        receive_handle
            .await
            .map_err(Box::<dyn std::error::Error + Send + Sync>::from)?;
    }
    Ok(())
}

pub async fn handle_pumpfun_watcher(
    receiver: &mut UdpShredReceiver,
    state: &ShredsUdpState,
    cfg: &ShredsUdpConfig,
    policy: DeshredPolicy,
    watch_cfg: Arc<ProgramWatchConfig>,
) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let datagram = receiver.recv_raw().await?;
    let payload_len = datagram.payload.len();
    if cfg.log_raw {
        let recv_ts = Utc::now();
        let preview: String = datagram
            .payload
            .iter()
            .take(48)
            .map(|b| format!("{:02x}", b))
            .collect::<Vec<_>>()
            .join(" ");

        info!(
            "recv {} bytes from {} at {} | preview: {}{}",
            payload_len,
            datagram.from,
            recv_ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            preview,
            if payload_len > 48 { " ..." } else { "" }
        );
    }

    if let Some(shred_info) = decode_udp_datagram(&datagram, state, cfg).await {
        match insert_shred(shred_info, &datagram, state, cfg, &policy).await {
            ShredInsertOutcome::Ready(ready) => {
                if cfg.log_deshred_attempts {
                    if let Some(st) = &ready.status {
                        info!(
                            "deshred attempt {}",
                            format_status(ready.key.slot, ready.key.version, ready.key.fec_set, st)
                        );
                    }
                }
                let key = ready.key;
                process_ready_batch(ready, state, cfg, watch_cfg.clone()).await;
                while let Some(ready) = state.next_ready_segment(key.slot, key.version).await {
                    process_ready_batch(ready, state, cfg, watch_cfg.clone()).await;
                }
            }
            ShredInsertOutcome::Deferred {
                key,
                reason,
                status,
                ..
            } => {
                if cfg.log_deferred {
                    if let Some(st) = status {
                        info!(
                            "deshred deferred reason={} {}",
                            reason,
                            format_status(key.slot, key.version, key.fec_set, &st)
                        );
                    } else {
                        info!(
                            "deshred deferred reason={} slot={} ver={} fec_set={}",
                            reason, key.slot, key.version, key.fec_set
                        );
                    }
                }
            }
            ShredInsertOutcome::Buffered { .. } | ShredInsertOutcome::Skipped => {}
        }
        return Ok(());
    }

    if cfg.log_raw {
        info!("UDP datagram filtered; raw size {}", payload_len);
    }

    Ok(())
}

/// What `process_ready_batch` did with one ready batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReadyBatchOutcome {
    Entries(usize),
    Marker(BlockMarkerKind),
    Failed,
}

fn update_parent_slot(marker: &VersionedBlockMarker) -> Option<u64> {
    let VersionedBlockMarker::V1(marker) = marker;
    match marker.as_update_parent()? {
        VersionedUpdateParent::V1(update) => Some(update.new_parent_slot),
    }
}

pub(super) async fn process_ready_batch(
    ready: ShredReadyBatch,
    state: &ShredsUdpState,
    cfg: &ShredsUdpConfig,
    watch_cfg: Arc<ProgramWatchConfig>,
) -> ReadyBatchOutcome {
    let metrics = state.metrics();
    let key = ready.key;
    match deshred_shreds_to_component(&ready.shreds) {
        Ok(BlockComponentPayload::Entries(entries)) => {
            let txs: Vec<&VersionedTransaction> =
                entries.iter().flat_map(|e| e.transactions.iter()).collect();
            info!(
                "deshred slot={} entries={} txs={}",
                key.slot,
                entries.len(),
                txs.len()
            );

            log_watch_events(
                key.slot,
                &txs,
                watch_cfg.as_ref(),
                cfg.log_watch_hits,
                cfg.pump_min_lamports,
            );

            if cfg.log_entries {
                let sigs: Vec<String> = first_signatures(
                    txs.iter().copied(),
                    usize::MAX, // include all non-vote sigs in preview
                    watch_cfg.skip_vote_txs,
                )
                .into_iter()
                .map(|s| s.to_string())
                .collect();
                info!(
                    "entries preview slot={} fec_set={} sigs_first_non_vote={:?}",
                    key.slot, key.fec_set, sigs
                );
            }

            state.complete_segment(&ready).await;
            ReadyBatchOutcome::Entries(entries.len())
        }
        Ok(BlockComponentPayload::BlockMarker { kind, marker }) => {
            metrics.inc_block_marker(kind);
            match marker.as_ref().and_then(update_parent_slot) {
                Some(new_parent_slot) => info!(
                    "block marker slot={} kind={:?} new_parent_slot={}",
                    key.slot, kind, new_parent_slot
                ),
                None => info!("block marker slot={} kind={:?}", key.slot, kind),
            }

            state.complete_segment(&ready).await;
            ReadyBatchOutcome::Marker(kind)
        }
        Err(e) => {
            let err_str = e.to_string();
            if err_str.contains("entry decode failed")
                || err_str.contains("invalid transaction message version")
            {
                metrics.inc_entry_decode_failed();
                metrics.inc_fec_set_evicted_on_decode();
            }
            if cfg.log_deshred_errors {
                error!(
                    "deshred failed for slot {} fec_set {}: {}",
                    key.slot, key.fec_set, e
                );
                if let Some(st) = &ready.status {
                    error!(
                        "deshred context {}",
                        format_status(key.slot, key.version, key.fec_set, st)
                    );
                }
            }
            state.suppress_segment(&ready).await;
            ReadyBatchOutcome::Failed
        }
    }
}

fn format_status(slot: u64, version: u16, fec_set: u32, st: &BatchStatus) -> String {
    format!(
        concat!(
            "slot={} ver={} fec_set={} have_data={} code={} ",
            "required_data={:?} required_data_from_data={:?} ",
            "required_data_from_code={:?} data_complete_seen={} ",
            "missing_preview={:?} missing_ranges={:?} dup_data={} dup_code={} ",
            "expected_first_coding_index={:?} expected_num_data={:?} ",
            "expected_num_coding={:?} coding_summary={}",
        ),
        slot,
        version,
        fec_set,
        st.data_len,
        st.code_len,
        st.required_data,
        st.required_data_from_data,
        st.required_data_from_code,
        st.data_complete_seen,
        st.missing,
        st.missing_ranges,
        st.dup_data,
        st.dup_code,
        st.expected_first_coding_index,
        st.expected_num_data,
        st.expected_num_coding,
        st.coding_summary.describe(),
    )
}
