//! Keeping a shred, and what it completes.

use super::{
    buffers::{MAX_IN_FLIGHT_FEC, MAX_IN_FLIGHT_SLOT_VERSIONS},
    config::ShredsUdpConfig,
    fec_batch::{BatchStatus, FecCommitment, FecKey},
    prefilter::DecodedShred,
    receiver::UdpDatagram,
    slot_batch::SlotKey,
    state::{RecoveryMode, ShredsUdpState, DATA_ONLY_CODE_MATCH_ERROR},
};
use crate::shred::{self, Shred};
use chrono::Utc;
use log::info;
use std::time::Instant;

#[derive(Clone, Copy)]
pub struct DeshredPolicy {
    pub require_code_match: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum ShredSource {
    Data,
    Coding,
}

#[derive(Debug)]
pub struct ShredReadyBatch {
    pub key: FecKey,
    pub shreds: Vec<Shred>,
    pub status: Option<BatchStatus>,
    pub source: ShredSource,
}

#[derive(Debug)]
pub enum ShredInsertOutcome {
    Ready(ShredReadyBatch),
    Deferred {
        key: FecKey,
        source: ShredSource,
        reason: String,
        status: Option<BatchStatus>,
    },
    Buffered {
        key: FecKey,
        source: ShredSource,
    },
    Skipped,
}

/// Insert a decoded shred into the in-memory FEC buffer and report readiness.
pub async fn insert_shred(
    decoded: DecodedShred,
    datagram: &UdpDatagram,
    state: &ShredsUdpState,
    cfg: &ShredsUdpConfig,
    policy: &DeshredPolicy,
) -> ShredInsertOutcome {
    let slot = decoded.shred.slot();
    let version = decoded.shred.version();
    let fec_set = decoded.shred.fec_set_index();
    let key = FecKey {
        slot,
        version,
        fec_set,
    };
    let metrics = &state.metrics;

    let shred = decoded.shred;
    let data = shred.is_data();
    let source = if data {
        ShredSource::Data
    } else {
        ShredSource::Coding
    };
    if state.recovery_mode == RecoveryMode::DataOnly {
        // Low-level callers can supply a fresh policy or an already decoded shred.
        if policy.require_code_match || cfg.require_code_match {
            return ShredInsertOutcome::Deferred {
                key,
                source,
                reason: DATA_ONLY_CODE_MATCH_ERROR.into(),
                status: None,
            };
        }
        if !data {
            return ShredInsertOutcome::Skipped;
        }
    }

    {
        let mut recent = state.recent.lock().await;
        if *recent
            .require_code_match
            .get_or_insert(policy.require_code_match)
            != policy.require_code_match
        {
            return ShredInsertOutcome::Deferred {
                key,
                source,
                reason: "changing require_code_match requires a fresh receiver state".into(),
                status: None,
            };
        }
        let now = Instant::now();
        if recent.completed.contains(&key, now, state.completed_ttl)
            || recent.suppressed.contains(&key, now, state.suppressed_ttl)
        {
            return ShredInsertOutcome::Skipped;
        }
    }

    if cfg.log_shreds {
        info!(
            "shred {:?} slot={} idx={} ver={} fec_set={} from={} bytes={} canonical={}",
            source,
            slot,
            shred.index(),
            version,
            fec_set,
            datagram.from,
            decoded.received_len,
            decoded.canonical_len
        );
    }
    let strict = state
        .validation
        .strict_fec_from
        .is_some_and(|first| slot >= first);
    let commitment = if strict || policy.require_code_match {
        if shred.check_simd0504().is_err() {
            metrics.inc_fec_mismatch();
            return ShredInsertOutcome::Skipped;
        }
        let Some(commitment) = FecCommitment::from_shred(&shred) else {
            metrics.inc_fec_mismatch();
            return ShredInsertOutcome::Skipped;
        };
        Some(commitment)
    } else {
        None
    };
    let recovery = {
        let mut buf = state.shred_buffer.lock().await;
        buf.update(
            key,
            MAX_IN_FLIGHT_FEC,
            |k| k.slot.saturating_add(128) < slot,
            |batch| {
                if let Some(id) = &commitment {
                    if !batch.accept_observation(id, &shred) {
                        metrics.inc_fec_mismatch();
                        return None;
                    }
                }
                let inserted = if data {
                    batch.insert_data_shred(shred.clone(), metrics)
                } else {
                    batch.insert_code_shred(shred.clone(), metrics)
                };
                if !inserted {
                    return None;
                }

                Some(
                    state.recovery_mode == RecoveryMode::Recover
                        && batch.needs_recovery(policy.require_code_match),
                )
            },
        )
    };
    let Some(recovery) = recovery else {
        return ShredInsertOutcome::Skipped;
    };

    if data {
        if let Some(samples) = &state.latency_samples {
            samples.observe(slot, Utc::now);
        }
    }

    // An arrived data packet can complete a segment even when this FEC also
    // reaches the erasure threshold. Deliver it before allocating RS buffers.
    if data && !policy.require_code_match {
        if let Some(segment) = insert_slot_data(
            state,
            key,
            std::iter::once(shred),
            commitment.as_ref(),
            false,
        )
        .await
        {
            return ShredInsertOutcome::Ready(ready_batch(state, segment).await);
        }
    }
    if recovery {
        for _ in 0..2 {
            let inputs = {
                let mut batches = state.shred_buffer.lock().await;
                batches
                    .entries
                    .get_mut(&key)
                    .and_then(|batch| batch.take_recovery_inputs(policy.require_code_match))
            };
            let Some((inputs, ticket)) = inputs else {
                break;
            };
            let rebuilt = shred::recover_fec_set(&inputs);
            if let Some(ticket) = &ticket {
                let _ = ticket.set(rebuilt.is_ok());
            }
            match rebuilt {
                Ok(rebuilt) => {
                    let recovered_id =
                        FecCommitment::from_shred(&rebuilt[0]).expect("verified FEC");
                    if let Some(segment) =
                        insert_slot_data(state, key, rebuilt, Some(&recovered_id), true).await
                    {
                        return ShredInsertOutcome::Ready(ready_batch(state, segment).await);
                    }
                    break;
                }
                Err(_) => metrics.inc_fec_mismatch(),
            }
            // If all data arrived concurrently with a failed mixed attempt,
            // perform the one checked-mode retry now, including received parity.
            if ticket.is_none() || !policy.require_code_match {
                break;
            }
        }
    }
    ShredInsertOutcome::Buffered { key, source }
}

pub(super) async fn insert_slot_data(
    state: &ShredsUdpState,
    key: FecKey,
    shreds: impl IntoIterator<Item = Shred>,
    commitment: Option<&FecCommitment>,
    rebuilt: bool,
) -> Option<Vec<Shred>> {
    let mut slots = state.slot_data_buffer.lock().await;
    let slot_key = SlotKey {
        slot: key.slot,
        version: key.version,
    };
    slots.update(
        slot_key,
        MAX_IN_FLIGHT_SLOT_VERSIONS,
        |k| k.slot.saturating_add(128) < key.slot,
        |batch| {
            for shred in shreds {
                batch.store_data_shred(shred, &state.metrics, commitment, rebuilt);
            }
            batch.ready_segment()
        },
    )
}

pub(super) async fn ready_batch(state: &ShredsUdpState, shreds: Vec<Shred>) -> ShredReadyBatch {
    // When multiple segments become ready, the triggering datagram can belong
    // to an earlier FEC set than the component's end.
    let last = shreds.last().expect("ready segment is non-empty");
    let key = FecKey {
        slot: last.slot(),
        version: last.version(),
        fec_set: last.fec_set_index(),
    };
    let buf = state.shred_buffer.lock().await;
    let status = buf.entries.get(&key).map(|batch| batch.status(key.fec_set));
    ShredReadyBatch {
        key,
        shreds,
        status,
        source: ShredSource::Data,
    }
}
