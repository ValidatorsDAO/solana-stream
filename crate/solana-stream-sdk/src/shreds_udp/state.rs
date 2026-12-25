//! What the tasks of a receiver share.

use super::{
    buffers::{BufferedShreds, RecentFecs, ShredBuffers, TimedFecs},
    config::ShredsUdpConfig,
    env::env_parse_u64,
    fec_batch::{FecKey, ShredBatch},
    insert::{ready_batch, ShredReadyBatch, ShredSource},
    latency::{BlockTimeCache, SlotSampler, TransactionsBySlot},
    metrics::ShredMetrics,
    slot_batch::{SlotDataBatch, SlotKey},
};
use crate::{
    shred::{self, Shred},
    Result, SolanaStreamError,
};
use std::{
    env,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

pub(super) const DATA_ONLY_CODE_MATCH_ERROR: &str =
    "data-only mode is incompatible with require_code_match";

#[derive(Clone)]
pub struct ShredsUdpState {
    pub(super) recovery_mode: RecoveryMode,
    pub(super) validation: ShredValidation,
    pub(super) latency_samples: Option<Arc<SlotSampler>>,
    pub(super) shred_buffer: Arc<Mutex<ShredBuffers<FecKey, ShredBatch>>>,
    pub(super) slot_data_buffer: Arc<Mutex<ShredBuffers<SlotKey, SlotDataBatch>>>,
    pub(super) recent: Arc<Mutex<RecentFecs>>,
    pub(super) block_time_cache: Option<BlockTimeCache>,
    pub(super) completed_ttl: Duration,
    pub(super) suppressed_ttl: Duration,
    pub(super) warnings: Arc<Mutex<TimedFecs>>,
    pub(super) metrics: Arc<ShredMetrics>,
}

/// Whether the UDP receive loop spends time reconstructing missing data shreds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RecoveryMode {
    /// Accept original data shreds only. Incomplete components may never be emitted.
    DataOnly,
    /// Use coding shreds to recover a missing component when enough shards arrive.
    #[default]
    Recover,
}

impl std::str::FromStr for RecoveryMode {
    type Err = SolanaStreamError;

    fn from_str(value: &str) -> Result<Self> {
        match value {
            "data-only" => Ok(Self::DataOnly),
            "recover" => Ok(Self::Recover),
            _ => Err(SolanaStreamError::Configuration(
                "UDP recovery mode must be data-only or recover".into(),
            )),
        }
    }
}

impl RecoveryMode {
    /// Read `SHREDS_UDP_RECOVERY_MODE`, defaulting to `recover` when unset.
    pub fn from_env() -> Result<Self> {
        match env::var("SHREDS_UDP_RECOVERY_MODE") {
            Ok(value) => value.parse(),
            Err(env::VarError::NotPresent) => Ok(Self::default()),
            Err(env::VarError::NotUnicode(_)) => Err(SolanaStreamError::Configuration(
                "SHREDS_UDP_RECOVERY_MODE must be valid UTF-8".into(),
            )),
        }
    }
}

/// First *effective shred slots* on the selected cluster. Agave delays shred
/// features until the first slot of the epoch following on-chain activation.
#[derive(Clone, Copy, Debug, Default)]
pub struct ShredValidation {
    pub fixed_fec_from: Option<u64>,
    pub proof_size_from: Option<u64>,
    pub strict_fec_from: Option<u64>,
}

impl ShredValidation {
    /// Load the three shred-validation gate cutovers from the environment.
    pub fn from_env() -> Self {
        Self {
            fixed_fec_from: env_parse_u64("SHREDS_UDP_FIXED_FEC_FROM"),
            proof_size_from: env_parse_u64("SHREDS_UDP_PROOF_SIZE_FROM"),
            strict_fec_from: env_parse_u64("SHREDS_UDP_STRICT_FEC_FROM"),
        }
    }

    pub(super) fn accepts(self, shred: &Shred) -> bool {
        let effective = |first: Option<u64>| first.is_some_and(|s| shred.slot() >= s);
        if effective(self.strict_fec_from) {
            return shred.check_simd0504().is_ok();
        }
        (!effective(self.proof_size_from)
            || shred.proof_size() == shred::PROOF_ENTRIES_FOR_32_32_BATCH)
            && (!effective(self.fixed_fec_from) || shred.check_fixed_fec().is_ok())
    }
}

impl ShredsUdpState {
    /// Use the 5.1 default (`Recover`) and environment gate cutovers.
    pub fn new(cfg: &ShredsUdpConfig) -> Self {
        Self::new_with_validation(cfg, ShredValidation::from_env())
    }

    /// Read the recovery mode and validation gate cutovers from the environment.
    pub fn from_env(cfg: &ShredsUdpConfig) -> Result<Self> {
        Self::new_with_recovery_mode(cfg, ShredValidation::from_env(), RecoveryMode::from_env()?)
    }

    /// Select a fixed recovery mode and gate cutovers for this receiver.
    /// Full code-match verification requires parity processing and is incompatible with `DataOnly`.
    pub fn new_with_recovery_mode(
        cfg: &ShredsUdpConfig,
        validation: ShredValidation,
        mode: RecoveryMode,
    ) -> Result<Self> {
        if mode == RecoveryMode::DataOnly && cfg.require_code_match {
            return Err(SolanaStreamError::Configuration(
                DATA_ONLY_CODE_MATCH_ERROR.into(),
            ));
        }
        Ok(Self {
            recovery_mode: mode,
            ..Self::new_with_validation(cfg, validation)
        })
    }

    /// The recovery mode shared by this state and all of its clones.
    pub fn recovery_mode(&self) -> RecoveryMode {
        self.recovery_mode
    }

    /// Use recovery with explicit gate cutovers, including for historical replay.
    pub fn new_with_validation(cfg: &ShredsUdpConfig, validation: ShredValidation) -> Self {
        Self {
            recovery_mode: RecoveryMode::Recover,
            validation,
            latency_samples: cfg
                .enable_latency_monitor
                .then(|| Arc::new(SlotSampler::default())),
            shred_buffer: Default::default(),
            slot_data_buffer: Default::default(),
            recent: Default::default(),
            block_time_cache: cfg
                .enable_latency_monitor
                .then(|| BlockTimeCache::new(&cfg.rpc_endpoint)),
            completed_ttl: cfg.completed_ttl,
            suppressed_ttl: cfg.evict_cooldown,
            warnings: Default::default(),
            metrics: Arc::new(ShredMetrics::default()),
        }
    }

    pub fn block_time_cache(&self) -> Option<BlockTimeCache> {
        self.block_time_cache.clone()
    }

    pub fn transactions_by_slot(&self) -> Option<TransactionsBySlot> {
        self.latency_samples
            .as_ref()
            .map(|samples| samples.pending.clone())
    }

    pub fn completed_ttl(&self) -> Duration {
        self.completed_ttl
    }

    pub fn suppressed_ttl(&self) -> Duration {
        self.suppressed_ttl
    }

    pub fn metrics(&self) -> Arc<ShredMetrics> {
        self.metrics.clone()
    }

    /// Drain another completed component after a reordered boundary or recovery
    /// makes multiple components ready. Call until `None` before receiving again.
    pub async fn next_ready_segment(&self, slot: u64, version: u16) -> Option<ShredReadyBatch> {
        let shreds = {
            let mut slots = self.slot_data_buffer.lock().await;
            let batch = slots.entries.get_mut(&SlotKey { slot, version })?;
            let before = batch.buffered();
            let shreds = batch.ready_segment()?;
            let removed = before - batch.buffered();
            slots.resident -= removed;
            shreds
        };
        Some(ready_batch(self, shreds).await)
    }

    /// Finish all FEC sets making up a successfully decoded component.
    pub async fn complete_segment(&self, ready: &ShredReadyBatch) {
        self.finish_segment(ready, true).await;
    }

    /// Suppress all FEC sets making up a component that failed to decode.
    pub async fn suppress_segment(&self, ready: &ShredReadyBatch) {
        self.finish_segment(ready, false).await;
    }

    pub(super) async fn finish_segment(&self, ready: &ShredReadyBatch, success: bool) {
        let mut batches = self.shred_buffer.lock().await;
        let mut recent = self.recent.lock().await;
        let now = Instant::now();
        let mut previous = None;
        for shred in &ready.shreds {
            let key = FecKey {
                slot: shred.slot(),
                version: shred.version(),
                fec_set: shred.fec_set_index(),
            };
            if previous == Some(key) {
                continue;
            }
            previous = Some(key);
            if let Some(batch) = batches.entries.remove(&key) {
                batches.resident -= batch.buffered();
            }
            if !success {
                recent.suppressed.mark(key, now, self.suppressed_ttl);
            } else if matches!(ready.source, ShredSource::Data) {
                recent.completed.mark(key, now, self.completed_ttl);
            }
        }
    }

    pub async fn remove_batch(&self, key: &FecKey) {
        let mut buf = self.shred_buffer.lock().await;
        if let Some(batch) = buf.entries.remove(key) {
            buf.resident -= batch.buffered();
        }
    }

    pub async fn mark_completed(&self, key: FecKey) {
        self.recent
            .lock()
            .await
            .completed
            .mark(key, Instant::now(), self.completed_ttl);
    }

    pub async fn mark_suppressed(&self, key: FecKey) {
        self.recent
            .lock()
            .await
            .suppressed
            .mark(key, Instant::now(), self.suppressed_ttl);
    }
}
