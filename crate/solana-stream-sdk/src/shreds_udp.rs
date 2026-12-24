//! Shreds over UDP: receiving, checking, repairing and decoding them.

mod buffers;
mod config;
mod deshred;
mod env;
mod fec_batch;
mod insert;
mod latency;
mod metrics;
mod prefilter;
mod receiver;
mod run;
mod slot_batch;
mod state;
#[cfg(test)]
mod tests;
mod watch;

pub use config::{
    ShredsUdpConfig, DEFAULT_BIND_ADDR, DEFAULT_COMPLETED_TTL, DEFAULT_EVICT_COOLDOWN,
    DEFAULT_MAX_FUTURE_SLOT, DEFAULT_RPC_ENDPOINT, DEFAULT_STRICT_NUM_CODING,
    DEFAULT_STRICT_NUM_DATA, DEFAULT_WATCH_AUTHORITY, DEFAULT_WATCH_PROGRAM_ID,
};
pub use deshred::{deshred_shreds_to_component, deshred_shreds_to_entries};
pub use fec_batch::{BatchStatus, CodingHeaderSummary, FecKey};
pub use insert::{insert_shred, DeshredPolicy, ShredInsertOutcome, ShredReadyBatch, ShredSource};
pub use latency::{latency_monitor_task, BlockTimeCache, TransactionsBySlot};
pub use metrics::ShredMetrics;
pub use prefilter::{decode_udp_datagram, DecodedShred};
pub use receiver::{UdpDatagram, UdpShredReceiver};
pub use run::{handle_pumpfun_watcher, run_shreds_udp, run_shreds_udp_with_recovery_mode};
pub use state::{RecoveryMode, ShredValidation, ShredsUdpState};
pub use watch::{collect_watch_events, log_watch_events, WatchEvent};
