//! From a datagram to a shred that is worth keeping.

use super::{
    config::ShredsUdpConfig,
    fec_batch::{decode_coding_header, FecKey},
    receiver::UdpDatagram,
    state::{RecoveryMode, ShredsUdpState},
};
use crate::shred::{
    self, Shred, DATA_SHRED_PAYLOAD_SIZE, MAX_CODE_SHREDS_PER_SLOT, MAX_DATA_SHREDS_PER_SLOT,
    SIZE_OF_NONCE,
};
use log::{info, warn};
use solana_packet::PACKET_DATA_SIZE;
use std::{sync::atomic::Ordering, time::Instant};

pub(super) const COMMON_HEADER_LEN: usize = 83;
pub(super) const CODING_HEADER_LEN: usize = 6;
const SHRED_PAYLOAD_SIZE: usize = PACKET_DATA_SIZE - SIZE_OF_NONCE;
// Agave Merkle data shreds (`merkle::ShredData::SIZE_OF_PAYLOAD`).
const MERKLE_DATA_SHRED_PAYLOAD_SIZE: usize = DATA_SHRED_PAYLOAD_SIZE;
const MERKLE_DATA_SHRED_PAYLOAD_WITH_NONCE: usize = MERKLE_DATA_SHRED_PAYLOAD_SIZE + SIZE_OF_NONCE;
// Maximum UDP payload we expect to receive (legacy/repair shreds with nonce).
const MAX_UDP_PAYLOAD_SIZE: usize = PACKET_DATA_SIZE;

#[derive(Debug, Clone)]
pub struct DecodedShred {
    pub shred: Shred,
    pub received_len: usize,
    pub canonical_len: usize,
}

impl DecodedShred {
    pub fn canonical_payload_len(&self) -> usize {
        self.canonical_len
    }
}

/// Decode and prefilter a UDP datagram into a sanitized shred.
/// In `DataOnly` mode, coding packets return `None` before the decoder copies their payload.
pub async fn decode_udp_datagram(
    datagram: &UdpDatagram,
    state: &ShredsUdpState,
    cfg: &ShredsUdpConfig,
) -> Option<DecodedShred> {
    prefilter_shred(datagram, state, cfg).await
}

pub(super) fn decode_shred(payload: &[u8]) -> Option<DecodedShred> {
    match Shred::new_from_serialized_shred(payload.to_vec()) {
        Ok(shred) => {
            let canonical_len = shred.payload().len();
            Some(DecodedShred {
                received_len: payload.len(),
                canonical_len,
                shred,
            })
        }
        Err(_) => None,
    }
}

async fn prefilter_shred(
    datagram: &UdpDatagram,
    state: &ShredsUdpState,
    cfg: &ShredsUdpConfig,
) -> Option<DecodedShred> {
    let metrics = state.metrics();
    let payload_len = datagram.payload.len();

    match payload_len {
        MERKLE_DATA_SHRED_PAYLOAD_SIZE => {
            if metrics.inc_payload_len_merkle_data() == 0 {
                info!(
                    "observed merkle data shred payload len={} from {} (Agave merkle sizing)",
                    payload_len, datagram.from
                );
            }
        }
        SHRED_PAYLOAD_SIZE => {
            metrics.inc_payload_len_legacy();
        }
        PACKET_DATA_SIZE | MERKLE_DATA_SHRED_PAYLOAD_WITH_NONCE => {
            metrics.inc_payload_len_with_nonce();
        }
        _ => {
            let n = metrics.inc_payload_len_other();
            if n.is_multiple_of(50) {
                warn!(
                    "unexpected UDP payload len={} from {} (merkle={} legacy={} with_nonce={} max={})",
                    payload_len,
                    datagram.from,
                    MERKLE_DATA_SHRED_PAYLOAD_SIZE,
                    SHRED_PAYLOAD_SIZE,
                    PACKET_DATA_SIZE,
                    MAX_UDP_PAYLOAD_SIZE
                );
            }
        }
    }

    if payload_len > MAX_UDP_PAYLOAD_SIZE {
        metrics.inc_payload_size_mismatch();
        warn!(
            "drop packet too large len={} (max {}); from {}",
            payload_len, MAX_UDP_PAYLOAD_SIZE, datagram.from
        );
        return None;
    }

    if payload_len < COMMON_HEADER_LEN {
        metrics.inc_payload_size_mismatch();
        warn!(
            "drop packet too small len={} (need at least {}) from {}",
            payload_len, COMMON_HEADER_LEN, datagram.from
        );
        return None;
    }

    if state.recovery_mode == RecoveryMode::DataOnly
        && matches!(
            shred::wire::get_shred_type(&datagram.payload),
            Ok(shred::ShredType::Code)
        )
    {
        return None;
    }

    let decoded = match decode_shred(datagram.payload.as_slice()) {
        Some(s) => s,
        None => {
            let n = metrics
                .payload_size_mismatch
                .fetch_add(1, Ordering::Relaxed);
            if n.is_multiple_of(100) {
                warn!(
                    "drop packet: not a valid shred len={} from {} (merkle={} legacy={} with_nonce={} max={})",
                    payload_len,
                    datagram.from,
                    MERKLE_DATA_SHRED_PAYLOAD_SIZE,
                    SHRED_PAYLOAD_SIZE,
                    PACKET_DATA_SIZE,
                    MAX_UDP_PAYLOAD_SIZE
                );
            }
            return None;
        }
    };
    let key = FecKey {
        slot: decoded.shred.slot(),
        version: decoded.shred.version(),
        fec_set: decoded.shred.fec_set_index(),
    };

    if decoded.received_len > decoded.canonical_payload_len() {
        let extra = decoded.received_len - decoded.canonical_payload_len();
        let n = metrics.inc_payload_trailing();
        if n.is_multiple_of(100) {
            info!(
                concat!(
                    "shred received with trailing bytes slot={} ver={} fec_set={} ",
                    "recv_len={} canonical={} extra={} from={}",
                ),
                key.slot,
                key.version,
                key.fec_set,
                decoded.received_len,
                decoded.canonical_payload_len(),
                extra,
                datagram.from
            );
        }
    }

    if let Some(root) = cfg.slot_window_root {
        if decoded.shred.slot() > root.saturating_add(cfg.slot_window_max_future) {
            metrics.inc_slot_window_future();
            warn_once(
                state,
                key,
                "drop shred beyond slot window (future)",
                cfg.warn_once_per_fec,
            )
            .await;
            return None;
        }
        if decoded.shred.slot() < root {
            metrics.inc_slot_window_past();
            warn_once(
                state,
                key,
                "drop shred outside slot window (past)",
                cfg.warn_once_per_fec,
            )
            .await;
            return None;
        }
    }

    // The constructor already sanitized the immutable shred. Agave's packet
    // filter adds fixed-FEC constraints above that decoder layer.
    if !state.validation.accepts(&decoded.shred) {
        metrics.inc_fec_mismatch();
        return None;
    }

    match &decoded.shred {
        Shred::ShredData(_data) => {
            if decoded.shred.index() as usize >= MAX_DATA_SHREDS_PER_SLOT {
                metrics.inc_index_oob();
                warn_once(state, key, "data shred index oob", cfg.warn_once_per_fec).await;
                return None;
            }
        }
        Shred::ShredCode(_code) => {
            let Some(header) = decode_coding_header(&decoded.shred) else {
                metrics.inc_sanitize_fail_code();
                warn_once(
                    state,
                    key,
                    "coding header parse failed",
                    cfg.warn_once_per_fec,
                )
                .await;
                return None;
            };

            if decoded.shred.index() as usize >= MAX_CODE_SHREDS_PER_SLOT {
                metrics.inc_index_oob();
                warn_once(state, key, "coding shred index oob", cfg.warn_once_per_fec).await;
                return None;
            }

            if cfg.strict_fec
                && (header.num_data_shreds > cfg.strict_num_data
                    || header.num_coding_shreds > cfg.strict_num_coding)
            {
                metrics.inc_fec_mismatch();
                warn_once(
                    state,
                    key,
                    "coding shred exceeds strict fec sizing",
                    cfg.warn_once_per_fec,
                )
                .await;
                return None;
            }

            if header.first_coding_index != decoded.shred.fec_set_index() {
                metrics.inc_fec_mismatch();
                warn_once(
                    state,
                    key,
                    "coding first index does not match fec_set_index",
                    cfg.warn_once_per_fec,
                )
                .await;
                return None;
            }

            let fec_size = u32::from(header.num_data_shreds)
                .saturating_add(u32::from(header.num_coding_shreds));
            if decoded.shred.index() >= header.first_coding_index.saturating_add(fec_size) {
                metrics.inc_index_oob();
                warn_once(
                    state,
                    key,
                    "coding shred index outside fec set",
                    cfg.warn_once_per_fec,
                )
                .await;
                return None;
            }
        }
    }

    Some(decoded)
}

async fn warn_once(state: &ShredsUdpState, key: FecKey, msg: &str, warn_once: bool) {
    if !warn_once {
        warn!(
            "slot={} ver={} fec_set={} {}",
            key.slot, key.version, key.fec_set, msg
        );
        return;
    }
    let mut warnings = state.warnings.lock().await;
    let now = Instant::now();
    let ttl = state.completed_ttl();
    let already_seen = warnings.contains(&key, now, ttl);
    warnings.mark(key, now, ttl);
    if !already_seen {
        warn!(
            "slot={} ver={} fec_set={} {}",
            key.slot, key.version, key.fec_set, msg
        );
    }
}
