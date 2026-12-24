//! What a receiver counts.

use crate::block_marker::BlockMarkerKind;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default)]
pub struct ShredMetrics {
    pub(super) payload_size_mismatch: AtomicU64,
    pub(super) payload_trailing: AtomicU64,
    pub(super) payload_len_merkle_data: AtomicU64,
    pub(super) payload_len_legacy: AtomicU64,
    pub(super) payload_len_with_nonce: AtomicU64,
    pub(super) payload_len_other: AtomicU64,
    pub(super) sanitize_fail_code: AtomicU64,
    pub(super) slot_window_future: AtomicU64,
    pub(super) slot_window_past: AtomicU64,
    pub(super) fec_mismatch: AtomicU64,
    pub(super) index_oob: AtomicU64,
    pub(super) duplicate_conflict: AtomicU64,
    pub(super) entry_decode_failed: AtomicU64,
    pub(super) fec_set_evicted_on_decode: AtomicU64,
    pub(super) block_marker_footer: AtomicU64,
    pub(super) block_marker_header: AtomicU64,
    pub(super) block_marker_update_parent: AtomicU64,
    pub(super) block_marker_genesis_certificate: AtomicU64,
    pub(super) block_marker_unknown: AtomicU64,
}

impl ShredMetrics {
    /// Number of block markers of `kind` reported by the receiver so far.
    pub fn block_marker_count(&self, kind: BlockMarkerKind) -> u64 {
        self.block_marker_counter(kind).load(Ordering::Relaxed)
    }
    pub(super) fn block_marker_counter(&self, kind: BlockMarkerKind) -> &AtomicU64 {
        match kind {
            BlockMarkerKind::BlockFooter => &self.block_marker_footer,
            BlockMarkerKind::BlockHeader => &self.block_marker_header,
            BlockMarkerKind::UpdateParent => &self.block_marker_update_parent,
            BlockMarkerKind::GenesisCertificate => &self.block_marker_genesis_certificate,
            BlockMarkerKind::Unknown => &self.block_marker_unknown,
        }
    }
    pub(super) fn inc_block_marker(&self, kind: BlockMarkerKind) {
        self.block_marker_counter(kind)
            .fetch_add(1, Ordering::Relaxed);
    }
    pub(super) fn inc_payload_size_mismatch(&self) {
        self.payload_size_mismatch.fetch_add(1, Ordering::Relaxed);
    }
    pub(super) fn inc_payload_trailing(&self) -> u64 {
        self.payload_trailing.fetch_add(1, Ordering::Relaxed)
    }
    pub(super) fn inc_payload_len_merkle_data(&self) -> u64 {
        self.payload_len_merkle_data.fetch_add(1, Ordering::Relaxed)
    }
    pub(super) fn inc_payload_len_legacy(&self) -> u64 {
        self.payload_len_legacy.fetch_add(1, Ordering::Relaxed)
    }
    pub(super) fn inc_payload_len_with_nonce(&self) -> u64 {
        self.payload_len_with_nonce.fetch_add(1, Ordering::Relaxed)
    }
    pub(super) fn inc_payload_len_other(&self) -> u64 {
        self.payload_len_other.fetch_add(1, Ordering::Relaxed)
    }
    pub(super) fn inc_sanitize_fail_code(&self) {
        self.sanitize_fail_code.fetch_add(1, Ordering::Relaxed);
    }
    pub(super) fn inc_slot_window_future(&self) {
        self.slot_window_future.fetch_add(1, Ordering::Relaxed);
    }
    pub(super) fn inc_slot_window_past(&self) {
        self.slot_window_past.fetch_add(1, Ordering::Relaxed);
    }
    pub(super) fn inc_fec_mismatch(&self) {
        self.fec_mismatch.fetch_add(1, Ordering::Relaxed);
    }
    pub(super) fn inc_index_oob(&self) {
        self.index_oob.fetch_add(1, Ordering::Relaxed);
    }
    pub(super) fn inc_duplicate_conflict(&self) {
        self.duplicate_conflict.fetch_add(1, Ordering::Relaxed);
    }
    pub(super) fn inc_entry_decode_failed(&self) {
        self.entry_decode_failed.fetch_add(1, Ordering::Relaxed);
    }
    pub(super) fn inc_fec_set_evicted_on_decode(&self) {
        self.fec_set_evicted_on_decode
            .fetch_add(1, Ordering::Relaxed);
    }
}
