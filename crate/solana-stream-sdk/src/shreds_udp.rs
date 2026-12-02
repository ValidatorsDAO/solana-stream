use crate::{
    block_marker::{
        classify_block_marker, decode_block_component, BlockComponentPayload, BlockMarkerKind,
    },
    shred::{
        self, Shred, DATA_SHRED_PAYLOAD_SIZE, MAX_CODE_SHREDS_PER_SLOT, MAX_DATA_SHREDS_PER_SLOT,
        SIZE_OF_NONCE,
    },
    txn::{
        default_token_program_ids, detect_program_hit, first_signatures, parse_pubkeys, MintDetail,
        ProgramHit, ProgramWatchConfig,
    },
    Result, SolanaStreamError,
};
use chrono::Utc;
use log::{error, info, warn};
use serde::Deserialize;
use solana_entry::block_component::{VersionedBlockMarker, VersionedUpdateParent};
use solana_packet::PACKET_DATA_SIZE;
use solana_pubkey::Pubkey;
use solana_transaction::versioned::VersionedTransaction;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    env, fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};
use tokio::{net::UdpSocket, sync::Mutex};

const COMMON_HEADER_LEN: usize = 83;
const CODING_HEADER_LEN: usize = 6;
const SHRED_PAYLOAD_SIZE: usize = PACKET_DATA_SIZE - SIZE_OF_NONCE;
// Agave Merkle data shreds (`merkle::ShredData::SIZE_OF_PAYLOAD`).
const MERKLE_DATA_SHRED_PAYLOAD_SIZE: usize = DATA_SHRED_PAYLOAD_SIZE;
const MERKLE_DATA_SHRED_PAYLOAD_WITH_NONCE: usize = MERKLE_DATA_SHRED_PAYLOAD_SIZE + SIZE_OF_NONCE;
// Maximum UDP payload we expect to receive (legacy/repair shreds with nonce).
const MAX_UDP_PAYLOAD_SIZE: usize = PACKET_DATA_SIZE;

pub const DEFAULT_BIND_ADDR: &str = "0.0.0.0:10001";
pub const DEFAULT_RPC_ENDPOINT: &str = "https://api.mainnet-beta.solana.com";
pub const DEFAULT_WATCH_PROGRAM_ID: &str = "6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P"; // pump.fun program (sample)
pub const DEFAULT_WATCH_AUTHORITY: &str = "TSLvdd1pWpHVjahSpsvCXUbgwsL3JAcvokwaKt1eokM"; // pump.fun mint authority (sample)
pub const DEFAULT_COMPLETED_TTL: Duration = Duration::from_secs(30);
pub const DEFAULT_MAX_FUTURE_SLOT: u64 = 512;
pub const DEFAULT_STRICT_NUM_DATA: u16 = 32;
pub const DEFAULT_STRICT_NUM_CODING: u16 = 32;
pub const DEFAULT_EVICT_COOLDOWN: Duration = Duration::from_millis(300);

const DEFAULT_MAX_DATAGRAM_SIZE: usize = 65_536;
const DATA_ONLY_CODE_MATCH_ERROR: &str = "data-only mode is incompatible with require_code_match";

mod latency;
use latency::SlotSampler;
pub use latency::{latency_monitor_task, BlockTimeCache, TransactionsBySlot};

/// A raw UDP datagram without any decoding assumptions.
#[derive(Debug, Clone)]
pub struct UdpDatagram {
    /// Raw payload bytes.
    pub payload: Vec<u8>,
    /// Timestamp when the packet was received locally.
    pub received_at: Instant,
    /// Source address of the packet.
    pub from: std::net::SocketAddr,
}

/// Minimal UDP receiver for Shredstream traffic.
pub struct UdpShredReceiver {
    socket: UdpSocket,
    buffer: Vec<u8>,
}

impl UdpShredReceiver {
    /// Bind to a local address and prepare a UDP receiver.
    ///
    /// `bind_addr` is the local `ip:port` where shreds will be sent.
    /// `max_datagram_size` allows overriding the receive buffer size; defaults to 64 KiB.
    pub async fn bind(
        bind_addr: impl AsRef<str>,
        max_datagram_size: Option<usize>,
    ) -> Result<Self> {
        let socket = UdpSocket::bind(bind_addr.as_ref()).await?;
        let size = max_datagram_size
            .unwrap_or(DEFAULT_MAX_DATAGRAM_SIZE)
            .max(2048);

        Ok(Self {
            socket,
            buffer: vec![0u8; size],
        })
    }

    /// Return the bound local address.
    pub fn local_addr(&self) -> Result<std::net::SocketAddr> {
        Ok(self.socket.local_addr()?)
    }

    /// Receive a single UDP datagram without decoding.
    pub async fn recv_raw(&mut self) -> Result<UdpDatagram> {
        let (len, from) = self.socket.recv_from(&mut self.buffer).await?;
        let received_at = Instant::now();
        let payload = self.buffer[..len].to_vec();

        Ok(UdpDatagram {
            payload,
            received_at,
            from,
        })
    }
}

fn deshred_payload(shreds: &[Shred]) -> Result<Vec<u8>> {
    shred::deshred(shreds.iter().map(Shred::payload))
        .map_err(|e| SolanaStreamError::Serialization(format!("deshred failed: {e}")))
}

/// Attempt to deshred a batch of shreds into `Entry` items.
///
/// A block marker payload yields an empty vector; use
/// [`deshred_shreds_to_component`] to learn the marker kind.
///
/// The same empty vector is returned for an empty entry batch, a block marker and an
/// `Unknown` payload, so the three cannot be told apart here; use
/// [`deshred_shreds_to_component`] when that matters.
pub fn deshred_shreds_to_entries(shreds: &[Shred]) -> Result<Vec<solana_entry::entry::Entry>> {
    let data = deshred_payload(shreds)?;
    if classify_block_marker(&data).is_some() {
        return Ok(Vec::new());
    }

    crate::decode_entries(&data)
}

/// Attempt to deshred a batch of shreds into an entry batch or a block marker.
pub fn deshred_shreds_to_component(shreds: &[Shred]) -> Result<BlockComponentPayload> {
    decode_block_component(&deshred_payload(shreds)?)
}

#[derive(Clone)]
pub struct ShredsUdpConfig {
    pub bind_addr: String,
    pub rpc_endpoint: String,
    pub log_raw: bool,
    pub log_shreds: bool,
    pub log_entries: bool,
    pub log_deshred_attempts: bool,
    pub log_deshred_errors: bool,
    pub require_code_match: bool,
    pub skip_vote_sigs: bool,
    pub log_watch_hits: bool,
    pub log_deferred: bool,
    pub watch_program_ids: Vec<Pubkey>,
    pub watch_authorities: Vec<Pubkey>,
    pub token_program_ids: Vec<Pubkey>,
    pub completed_ttl: Duration,
    pub enable_latency_monitor: bool,
    pub strict_fec: bool,
    pub strict_num_data: u16,
    pub strict_num_coding: u16,
    pub slot_window_root: Option<u64>,
    pub slot_window_max_future: u64,
    pub evict_cooldown: Duration,
    pub warn_once_per_fec: bool,
    pub pump_min_lamports: u64,
}

#[derive(Clone)]
pub struct ShredsUdpState {
    recovery_mode: RecoveryMode,
    validation: ShredValidation,
    latency_samples: Option<Arc<SlotSampler>>,
    shred_buffer: Arc<Mutex<ShredBuffers<FecKey, ShredBatch>>>,
    slot_data_buffer: Arc<Mutex<ShredBuffers<SlotKey, SlotDataBatch>>>,
    recent: Arc<Mutex<RecentFecs>>,
    block_time_cache: Option<BlockTimeCache>,
    completed_ttl: Duration,
    suppressed_ttl: Duration,
    warnings: Arc<Mutex<TimedFecs>>,
    metrics: Arc<ShredMetrics>,
}

// Keep two payload references while a segment is in flight (one per FEC
// and one per slot). Both tables also cap keys for mostly-empty inputs.
const MAX_RESIDENT_SHREDS: usize = 65_536;
const MAX_IN_FLIGHT_FEC: usize = 2048;
const MAX_IN_FLIGHT_SLOT_VERSIONS: usize = 256;
const MAX_RECENT_FEC: usize = 131_072;

struct ShredBuffers<K, V> {
    entries: BTreeMap<K, V>,
    resident: usize,
}

impl<K: Ord, V> Default for ShredBuffers<K, V> {
    fn default() -> Self {
        Self {
            entries: BTreeMap::new(),
            resident: 0,
        }
    }
}

trait BufferedShreds {
    fn buffered(&self) -> usize;
}

impl BufferedShreds for ShredBatch {
    fn buffered(&self) -> usize {
        self.data_shreds.len() + self.code_shreds.len()
    }
}

impl BufferedShreds for SlotDataBatch {
    fn buffered(&self) -> usize {
        self.data_shreds.len()
    }
}

impl<K: Ord + Copy, V: BufferedShreds + Default> ShredBuffers<K, V> {
    fn update<R>(
        &mut self,
        key: K,
        max_keys: usize,
        expired: impl Fn(&K) -> bool,
        f: impl FnOnce(&mut V) -> R,
    ) -> R {
        while let Some((oldest, _)) = self.entries.first_key_value() {
            if !expired(oldest)
                && self.resident < MAX_RESIDENT_SHREDS
                && (self.entries.len() < max_keys || self.entries.contains_key(&key))
            {
                break;
            }
            let (_, batch) = self.entries.pop_first().expect("non-empty");
            self.resident -= batch.buffered();
        }
        let batch = self.entries.entry(key).or_default();
        self.resident -= batch.buffered();
        let result = f(batch);
        self.resident += batch.buffered();
        result
    }
}

#[derive(Default)]
struct RecentFecs {
    require_code_match: Option<bool>,
    completed: TimedFecs,
    suppressed: TimedFecs,
}

#[derive(Default)]
struct TimedFecs {
    entries: HashMap<FecKey, Instant>,
    order: VecDeque<(FecKey, Instant)>,
}

impl TimedFecs {
    fn contains(&self, key: &FecKey, now: Instant, ttl: Duration) -> bool {
        self.entries
            .get(key)
            .is_some_and(|at| now.saturating_duration_since(*at) < ttl)
    }
    fn mark(&mut self, key: FecKey, now: Instant, ttl: Duration) {
        while let Some(&(old, at)) = self.order.front() {
            if self.order.len() < MAX_RECENT_FEC && now.saturating_duration_since(at) < ttl {
                break;
            }
            self.order.pop_front();
            if self.entries.get(&old) == Some(&at) {
                self.entries.remove(&old);
            }
        }
        self.entries.insert(key, now);
        self.order.push_back((key, now));
    }
}

#[derive(Default)]
pub struct ShredMetrics {
    payload_size_mismatch: AtomicU64,
    payload_trailing: AtomicU64,
    payload_len_merkle_data: AtomicU64,
    payload_len_legacy: AtomicU64,
    payload_len_with_nonce: AtomicU64,
    payload_len_other: AtomicU64,
    sanitize_fail_code: AtomicU64,
    slot_window_future: AtomicU64,
    slot_window_past: AtomicU64,
    fec_mismatch: AtomicU64,
    index_oob: AtomicU64,
    duplicate_conflict: AtomicU64,
    entry_decode_failed: AtomicU64,
    fec_set_evicted_on_decode: AtomicU64,
    block_marker_footer: AtomicU64,
    block_marker_header: AtomicU64,
    block_marker_update_parent: AtomicU64,
    block_marker_genesis_certificate: AtomicU64,
    block_marker_unknown: AtomicU64,
}

impl ShredMetrics {
    /// Number of block markers of `kind` reported by the receiver so far.
    pub fn block_marker_count(&self, kind: BlockMarkerKind) -> u64 {
        self.block_marker_counter(kind).load(Ordering::Relaxed)
    }
    fn block_marker_counter(&self, kind: BlockMarkerKind) -> &AtomicU64 {
        match kind {
            BlockMarkerKind::BlockFooter => &self.block_marker_footer,
            BlockMarkerKind::BlockHeader => &self.block_marker_header,
            BlockMarkerKind::UpdateParent => &self.block_marker_update_parent,
            BlockMarkerKind::GenesisCertificate => &self.block_marker_genesis_certificate,
            BlockMarkerKind::Unknown => &self.block_marker_unknown,
        }
    }
    fn inc_block_marker(&self, kind: BlockMarkerKind) {
        self.block_marker_counter(kind)
            .fetch_add(1, Ordering::Relaxed);
    }
    fn inc_payload_size_mismatch(&self) {
        self.payload_size_mismatch.fetch_add(1, Ordering::Relaxed);
    }
    fn inc_payload_trailing(&self) -> u64 {
        self.payload_trailing.fetch_add(1, Ordering::Relaxed)
    }
    fn inc_payload_len_merkle_data(&self) -> u64 {
        self.payload_len_merkle_data.fetch_add(1, Ordering::Relaxed)
    }
    fn inc_payload_len_legacy(&self) -> u64 {
        self.payload_len_legacy.fetch_add(1, Ordering::Relaxed)
    }
    fn inc_payload_len_with_nonce(&self) -> u64 {
        self.payload_len_with_nonce.fetch_add(1, Ordering::Relaxed)
    }
    fn inc_payload_len_other(&self) -> u64 {
        self.payload_len_other.fetch_add(1, Ordering::Relaxed)
    }
    fn inc_sanitize_fail_code(&self) {
        self.sanitize_fail_code.fetch_add(1, Ordering::Relaxed);
    }
    fn inc_slot_window_future(&self) {
        self.slot_window_future.fetch_add(1, Ordering::Relaxed);
    }
    fn inc_slot_window_past(&self) {
        self.slot_window_past.fetch_add(1, Ordering::Relaxed);
    }
    fn inc_fec_mismatch(&self) {
        self.fec_mismatch.fetch_add(1, Ordering::Relaxed);
    }
    fn inc_index_oob(&self) {
        self.index_oob.fetch_add(1, Ordering::Relaxed);
    }
    fn inc_duplicate_conflict(&self) {
        self.duplicate_conflict.fetch_add(1, Ordering::Relaxed);
    }
    fn inc_entry_decode_failed(&self) {
        self.entry_decode_failed.fetch_add(1, Ordering::Relaxed);
    }
    fn inc_fec_set_evicted_on_decode(&self) {
        self.fec_set_evicted_on_decode
            .fetch_add(1, Ordering::Relaxed);
    }
}

impl Default for ShredsUdpConfig {
    fn default() -> Self {
        Self {
            bind_addr: DEFAULT_BIND_ADDR.to_string(),
            rpc_endpoint: DEFAULT_RPC_ENDPOINT.to_string(),
            log_raw: false,
            log_shreds: false,
            log_entries: false,
            log_deshred_attempts: false,
            log_deshred_errors: false,
            require_code_match: false,
            skip_vote_sigs: true,
            log_watch_hits: true,
            log_deferred: false,
            watch_program_ids: Vec::new(),
            watch_authorities: Vec::new(),
            token_program_ids: default_token_program_ids(),
            completed_ttl: DEFAULT_COMPLETED_TTL,
            enable_latency_monitor: false,
            strict_fec: true,
            strict_num_data: DEFAULT_STRICT_NUM_DATA,
            strict_num_coding: DEFAULT_STRICT_NUM_CODING,
            slot_window_root: None,
            slot_window_max_future: DEFAULT_MAX_FUTURE_SLOT,
            evict_cooldown: DEFAULT_EVICT_COOLDOWN,
            warn_once_per_fec: true,
            pump_min_lamports: 0,
        }
    }
}

impl ShredsUdpConfig {
    pub fn defaults() -> Self {
        Self::default()
    }

    pub fn from_embedded(raw: &str) -> Self {
        let mut cfg = Self::defaults();

        if let Some(file_cfg) = load_config_str(raw) {
            info!("Loaded embedded SHREDS_UDP_CONFIG");
            cfg = cfg.apply_file(file_cfg);
        } else {
            warn!("Failed to parse embedded SHREDS_UDP_CONFIG");
        }

        cfg = apply_env_overrides(cfg);
        info!("ShredsUdpConfig {}", cfg.describe());
        cfg
    }

    fn apply_file(mut self, file: ShredsUdpConfigFile) -> Self {
        if let Some(v) = file.bind_addr {
            self.bind_addr = v;
        }
        if let Some(v) = file.rpc_endpoint {
            self.rpc_endpoint = v;
        }
        if let Some(v) = file.log_raw {
            self.log_raw = v;
        }
        if let Some(v) = file.log_shreds {
            self.log_shreds = v;
        }
        if let Some(v) = file.log_entries {
            self.log_entries = v;
        }
        if let Some(v) = file.log_deshred_attempts {
            self.log_deshred_attempts = v;
        }
        if let Some(v) = file.log_deshred_errors {
            self.log_deshred_errors = v;
        }
        if let Some(v) = file.require_code_match {
            self.require_code_match = v;
        }
        if let Some(v) = file.skip_vote_sigs {
            self.skip_vote_sigs = v;
        }
        if let Some(v) = file.log_watch_hits {
            self.log_watch_hits = v;
        }
        if let Some(v) = file.log_deferred {
            self.log_deferred = v;
        }
        if let Some(v) = file.watch_program_ids {
            self.watch_program_ids = parse_pubkeys(Some(v.as_str()), &[]);
        }
        if let Some(v) = file.watch_authorities {
            self.watch_authorities = parse_pubkeys(Some(v.as_str()), &[]);
        }
        if let Some(v) = file.token_program_ids {
            self.token_program_ids = parse_pubkeys(Some(v.as_str()), &[]);
        }
        if let Some(ms) = file.completed_ttl_ms {
            self.completed_ttl = Duration::from_millis(ms);
        }
        if let Some(v) = file.enable_latency_monitor {
            self.enable_latency_monitor = v;
        }
        if let Some(v) = file.strict_fec {
            self.strict_fec = v;
        }
        if let Some(v) = file.strict_num_data {
            self.strict_num_data = v;
        }
        if let Some(v) = file.strict_num_coding {
            self.strict_num_coding = v;
        }
        if let Some(v) = file.slot_window_root {
            self.slot_window_root = Some(v);
        }
        if let Some(v) = file.slot_window_max_future {
            self.slot_window_max_future = v;
        }
        if let Some(ms) = file.evict_cooldown_ms {
            self.evict_cooldown = Duration::from_millis(ms);
        }
        if let Some(v) = file.warn_once_per_fec {
            self.warn_once_per_fec = v;
        }
        if let Some(v) = file.pump_min_lamports {
            self.pump_min_lamports = v;
        }
        self
    }

    fn env_override_pubkeys(primary_var: &str, legacy_var: &str) -> Option<Vec<Pubkey>> {
        if let Ok(raw) = env::var(primary_var) {
            return Some(parse_pubkeys(Some(raw.as_str()), &[]));
        }
        if let Ok(raw) = env::var(legacy_var) {
            return Some(parse_pubkeys(Some(raw.as_str()), &[]));
        }
        None
    }

    pub fn from_env() -> Self {
        let mut cfg = Self::defaults();

        let cwd = env::current_dir().ok();
        let exe_dir = env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|p| p.to_path_buf()));
        let cwd_display = cwd
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "<unknown>".to_string());
        let exe_display = exe_dir
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "<unknown>".to_string());
        let env_config = env::var("SHREDS_UDP_CONFIG").ok();
        let (config_path, searched_paths) =
            resolve_config_path(env_config.as_deref(), cwd.as_deref(), exe_dir.as_deref());

        if let Some(raw) = env_config.as_ref() {
            if !Path::new(raw).exists() {
                warn!(
                    "SHREDS_UDP_CONFIG={} not found; falling back to search paths",
                    raw
                );
            }
        }

        if let Some(path) = config_path {
            if let Some(file_cfg) = load_config_file(&path) {
                info!(
                    "Loaded SHREDS_UDP_CONFIG from {} (cwd={}, exe_dir={})",
                    path.display(),
                    cwd_display,
                    exe_display
                );
                cfg = cfg.apply_file(file_cfg);
            } else {
                warn!("Failed to load SHREDS_UDP_CONFIG from {}", path.display());
            }
        } else {
            warn!(
                "No SHREDS_UDP_CONFIG found (cwd={}, exe_dir={}, searched={})",
                cwd_display,
                exe_display,
                searched_paths
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }

        cfg = apply_env_overrides(cfg);
        info!("ShredsUdpConfig {}", cfg.describe());
        cfg
    }

    pub fn watch_config(&self) -> ProgramWatchConfig {
        ProgramWatchConfig::new(
            if self.watch_program_ids.is_empty() {
                parse_pubkeys(None, &[DEFAULT_WATCH_PROGRAM_ID])
            } else {
                self.watch_program_ids.clone()
            },
            if self.watch_authorities.is_empty() {
                parse_pubkeys(None, &[DEFAULT_WATCH_AUTHORITY])
            } else {
                self.watch_authorities.clone()
            },
        )
        .with_token_program_ids(if self.token_program_ids.is_empty() {
            default_token_program_ids()
        } else {
            self.token_program_ids.clone()
        })
        .with_skip_vote_txs(self.skip_vote_sigs)
    }

    /// Build a watch config without populating pump.fun defaults when the lists are empty.
    pub fn watch_config_no_defaults(&self) -> ProgramWatchConfig {
        ProgramWatchConfig::new(
            self.watch_program_ids.clone(),
            self.watch_authorities.clone(),
        )
        .with_token_program_ids(if self.token_program_ids.is_empty() {
            default_token_program_ids()
        } else {
            self.token_program_ids.clone()
        })
        .with_skip_vote_txs(self.skip_vote_sigs)
    }

    pub fn describe(&self) -> String {
        format!(
            "bind_addr={} rpc={} slot_window_root={:?} max_future={} strict_fec={} num_data={} num_coding={} require_code_match={} log_raw={} log_shreds={} log_entries={} log_deshred_attempts={} evict_cooldown_ms={} completed_ttl_ms={} warn_once_per_fec={} pump_min_lamports={}",
            self.bind_addr,
            crate::redact::redact_url(&self.rpc_endpoint),
            self.slot_window_root,
            self.slot_window_max_future,
            self.strict_fec,
            self.strict_num_data,
            self.strict_num_coding,
            self.require_code_match,
            self.log_raw,
            self.log_shreds,
            self.log_entries,
            self.log_deshred_attempts,
            self.evict_cooldown.as_millis(),
            self.completed_ttl.as_millis(),
            self.warn_once_per_fec,
            self.pump_min_lamports,
        )
    }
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

    fn accepts(self, shred: &Shred) -> bool {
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

    async fn finish_segment(&self, ready: &ShredReadyBatch, success: bool) {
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

#[derive(Clone, PartialEq, Eq)]
struct FecCommitment {
    root: solana_hash::Hash,
    chain: solana_hash::Hash,
    resigned: bool,
}

impl FecCommitment {
    fn from_shred(shred: &Shred) -> Option<Self> {
        Some(Self {
            root: shred.merkle_root().ok()?,
            chain: shred.chained_merkle_root().ok()?,
            resigned: shred.variant().resigned(),
        })
    }
}

#[derive(Clone)]
struct ObservedFec {
    commitment: FecCommitment,
    data: shred::FecData,
}

impl ObservedFec {
    fn accepts(&mut self, commitment: &FecCommitment, shred: &Shred) -> bool {
        if self.commitment != *commitment {
            return false;
        }
        match shred {
            Shred::ShredData(data) => self.data.observe(data).is_ok(),
            Shred::ShredCode(_) => true,
        }
    }
}

#[derive(Clone, Default)]
enum Recovery {
    #[default]
    Waiting,
    // A worker records its result outside the shared lock. The ticket stays
    // with its original batch even if the buffer evicts and recreates the key.
    Mixed(Arc<OnceLock<bool>>),
    Finished,
}

#[derive(Clone, Default)]
struct ShredBatch {
    observed: Option<ObservedFec>,
    recovery: Recovery,
    data_shreds: HashMap<u32, Shred>,
    code_shreds: HashMap<u32, Shred>,
    required_data: Option<usize>,
    required_data_from_data: Option<usize>,
    required_data_from_code: Option<usize>,
    data_complete_seen: bool,
    expected_first_coding_index: Option<u32>,
    expected_num_data: Option<u16>,
    expected_num_coding: Option<u16>,
    dup_data: usize,
    dup_code: usize,
}

#[derive(Clone, Default)]
struct SlotDataBatch {
    observed: BTreeMap<u32, ObservedFec>,
    data_shreds: BTreeMap<u32, Shred>,
    data_complete_indices: BTreeSet<u32>,
    boundary: Option<u32>,
}

#[derive(Debug)]
pub struct BatchStatus {
    pub data_len: usize,
    pub code_len: usize,
    pub required_data: Option<usize>,
    pub required_data_from_data: Option<usize>,
    pub required_data_from_code: Option<usize>,
    pub data_complete_seen: bool,
    pub missing: Vec<u32>,
    pub missing_ranges: Vec<(u32, u32)>,
    pub dup_data: usize,
    pub dup_code: usize,
    pub expected_first_coding_index: Option<u32>,
    pub expected_num_data: Option<u16>,
    pub expected_num_coding: Option<u16>,
    pub coding_summary: CodingHeaderSummary,
}

#[derive(Clone, Debug)]
struct CodingHeaderInfo {
    num_data_shreds: u16,
    num_coding_shreds: u16,
    position: u16,
    first_coding_index: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub struct FecKey {
    pub slot: u64,
    pub version: u16,
    pub fec_set: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
struct SlotKey {
    slot: u64,
    version: u16,
}

#[derive(Clone, Debug, Default)]
pub struct CodingHeaderSummary {
    pub parsed: usize,
    pub invalid: usize,
    pub num_data_shreds: Vec<usize>,
    pub num_coding_shreds: Vec<usize>,
    pub first_coding_indices: Vec<u32>,
    pub positions_preview: Vec<u16>,
}

impl CodingHeaderSummary {
    fn describe(&self) -> String {
        format!(
            "parsed={} invalid={} num_data={:?} num_coding={:?} first_coding_index={:?} pos_sample={:?}",
            self.parsed,
            self.invalid,
            self.num_data_shreds,
            self.num_coding_shreds,
            self.first_coding_indices,
            self.positions_preview
        )
    }
}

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

#[derive(Debug)]
pub struct WatchEvent {
    pub slot: u64,
    pub hit: ProgramHit,
    pub details: Vec<MintDetail>,
}

fn resolve_config_path(
    env_override: Option<&str>,
    cwd: Option<&Path>,
    exe_dir: Option<&Path>,
) -> (Option<PathBuf>, Vec<PathBuf>) {
    let mut searched = Vec::new();

    if let Some(raw) = env_override {
        let path = PathBuf::from(raw);
        searched.push(path.clone());
        if path.exists() {
            return (Some(path), searched);
        }
    }

    let mut candidates = Vec::new();
    if let Some(dir) = cwd {
        candidates.push(dir.join("settings.jsonc"));
        candidates.push(dir.join("settings.json"));
    }
    if let Some(dir) = exe_dir {
        candidates.push(dir.join("settings.jsonc"));
        candidates.push(dir.join("settings.json"));
    }
    candidates.push(PathBuf::from("client/shreds-udp-rs/settings.jsonc"));
    candidates.push(PathBuf::from("client/shreds-udp-rs/settings.json"));
    candidates.push(PathBuf::from("src/settings.jsonc"));
    candidates.push(PathBuf::from("src/settings.json"));

    let mut seen = HashSet::new();
    for path in candidates {
        if !seen.insert(path.clone()) {
            continue;
        }
        searched.push(path.clone());
        if path.exists() {
            return (Some(path), searched);
        }
    }

    (None, searched)
}

fn env_bool_opt(name: &str) -> Option<bool> {
    env::var(name).ok().and_then(|v| {
        let v = v.to_ascii_lowercase();
        match v.as_str() {
            "1" | "true" | "yes" | "on" => Some(true),
            "0" | "false" | "no" | "off" => Some(false),
            _ => None,
        }
    })
}

fn env_parse_u64(name: &str) -> Option<u64> {
    env::var(name).ok().and_then(|v| v.parse::<u64>().ok())
}

fn env_parse_u16(name: &str) -> Option<u16> {
    env::var(name).ok().and_then(|v| v.parse::<u16>().ok())
}

#[derive(Debug, Deserialize, Default)]
struct ShredsUdpConfigFile {
    bind_addr: Option<String>,
    rpc_endpoint: Option<String>,
    log_raw: Option<bool>,
    log_shreds: Option<bool>,
    log_entries: Option<bool>,
    log_deshred_attempts: Option<bool>,
    log_deshred_errors: Option<bool>,
    require_code_match: Option<bool>,
    skip_vote_sigs: Option<bool>,
    log_watch_hits: Option<bool>,
    log_deferred: Option<bool>,
    watch_program_ids: Option<String>,
    watch_authorities: Option<String>,
    token_program_ids: Option<String>,
    completed_ttl_ms: Option<u64>,
    enable_latency_monitor: Option<bool>,
    strict_fec: Option<bool>,
    strict_num_data: Option<u16>,
    strict_num_coding: Option<u16>,
    slot_window_root: Option<u64>,
    slot_window_max_future: Option<u64>,
    evict_cooldown_ms: Option<u64>,
    warn_once_per_fec: Option<bool>,
    pump_min_lamports: Option<u64>,
}

fn load_config_file(path: &Path) -> Option<ShredsUdpConfigFile> {
    let raw = fs::read_to_string(path).ok()?;
    load_config_str(&raw)
}

fn load_config_str(raw: &str) -> Option<ShredsUdpConfigFile> {
    serde_jsonc::from_str(raw)
        .or_else(|_| toml::from_str(raw))
        .ok()
}

fn parse_watch_list(primary_var: &str, legacy_var: &str, defaults: &[&str]) -> Vec<Pubkey> {
    if let Ok(raw) = env::var(primary_var) {
        let parsed = parse_pubkeys(Some(raw.as_str()), &[]);
        if !parsed.is_empty() {
            return parsed;
        }
    }

    if let Ok(raw) = env::var(legacy_var) {
        let parsed = parse_pubkeys(Some(raw.as_str()), defaults);
        if !parsed.is_empty() {
            return parsed;
        }
    }

    parse_pubkeys(None, defaults)
}

fn apply_env_overrides(mut cfg: ShredsUdpConfig) -> ShredsUdpConfig {
    let log_raw = env_bool_opt("SHREDS_UDP_LOG_RAW");
    let log_shreds = env_bool_opt("SHREDS_UDP_LOG_SHREDS");
    let log_entries = env_bool_opt("SHREDS_UDP_LOG_ENTRIES");
    let log_deshred_attempts = env_bool_opt("SHREDS_UDP_LOG_DESHRED_ATTEMPTS");
    let log_deshred_errors = env_bool_opt("SHREDS_UDP_LOG_DESHRED_ERRORS");
    let require_code_match = env_bool_opt("SHREDS_UDP_REQUIRE_CODE_MATCH");
    let skip_vote_sigs = env_bool_opt("SHREDS_UDP_SKIP_VOTE_SIGS");
    let log_watch_hits = env_bool_opt("SHREDS_UDP_LOG_WATCH_HITS");
    let log_deferred = env_bool_opt("SHREDS_UDP_LOG_DEFER");
    let watch_program_ids = {
        let primary = parse_watch_list(
            "SHREDS_UDP_WATCH_PROGRAM_IDS",
            "SHREDS_UDP_PUMPFUN_PROGRAM_IDS",
            &[],
        );
        if primary.is_empty() {
            parse_watch_list(
                "SHREDS_UDP_WATCH_PROGRAM_IDS",
                "SHREDS_UDP_PUMPFUN_PROGRAM_IDS",
                &[DEFAULT_WATCH_PROGRAM_ID],
            )
        } else {
            primary
        }
    };
    let watch_authorities = {
        let primary = parse_watch_list(
            "SHREDS_UDP_WATCH_AUTHORITIES",
            "SHREDS_UDP_PUMPFUN_AUTHORITIES",
            &[],
        );
        if primary.is_empty() {
            parse_watch_list(
                "SHREDS_UDP_WATCH_AUTHORITIES",
                "SHREDS_UDP_PUMPFUN_AUTHORITIES",
                &[DEFAULT_WATCH_AUTHORITY],
            )
        } else {
            primary
        }
    };
    let strict_fec = env_bool_opt("SHREDS_UDP_STRICT_FEC").unwrap_or(cfg.strict_fec);
    let strict_num_data =
        env_parse_u16("SHREDS_UDP_STRICT_NUM_DATA").unwrap_or(cfg.strict_num_data);
    let strict_num_coding =
        env_parse_u16("SHREDS_UDP_STRICT_NUM_CODING").unwrap_or(cfg.strict_num_coding);
    let slot_window_root = env_parse_u64("SHREDS_UDP_ROOT_SLOT");
    let slot_window_max_future =
        env_parse_u64("SHREDS_UDP_MAX_FUTURE").unwrap_or(cfg.slot_window_max_future);
    let evict_cooldown = env_parse_u64("SHREDS_UDP_EVICT_COOLDOWN_MS").map(Duration::from_millis);
    let warn_once_per_fec = env_bool_opt("SHREDS_UDP_WARN_ONCE");
    let pump_min_lamports = env_parse_u64("SHREDS_UDP_PUMP_MIN_LAMPORTS");

    cfg.rpc_endpoint = env::var("SOLANA_RPC_ENDPOINT").unwrap_or(cfg.rpc_endpoint);
    if let Some(v) = log_raw {
        cfg.log_raw = v;
    }
    if let Some(v) = log_shreds {
        cfg.log_shreds = v;
    }
    if let Some(v) = log_entries {
        cfg.log_entries = v;
    }
    if let Some(v) = log_deshred_attempts {
        cfg.log_deshred_attempts = v;
    }
    if let Some(v) = log_deshred_errors {
        cfg.log_deshred_errors = v;
    }
    if let Some(v) = require_code_match {
        cfg.require_code_match = v;
    }
    if let Some(v) = skip_vote_sigs {
        cfg.skip_vote_sigs = v;
    }
    if let Some(v) = log_watch_hits {
        cfg.log_watch_hits = v;
    }
    if let Some(v) = log_deferred {
        cfg.log_deferred = v;
    }
    if let Some(list) = ShredsUdpConfig::env_override_pubkeys(
        "SHREDS_UDP_WATCH_PROGRAM_IDS",
        "SHREDS_UDP_PUMPFUN_PROGRAM_IDS",
    ) {
        if !list.is_empty() {
            cfg.watch_program_ids = list;
        }
    } else {
        cfg.watch_program_ids = watch_program_ids;
    }
    if let Some(list) = ShredsUdpConfig::env_override_pubkeys(
        "SHREDS_UDP_WATCH_AUTHORITIES",
        "SHREDS_UDP_PUMPFUN_AUTHORITIES",
    ) {
        if !list.is_empty() {
            cfg.watch_authorities = list;
        }
    } else {
        cfg.watch_authorities = watch_authorities;
    }
    cfg.token_program_ids = default_token_program_ids();
    if let Some(ms) = env_parse_u64("SHREDS_UDP_COMPLETED_TTL_MS") {
        cfg.completed_ttl = Duration::from_millis(ms);
    }
    cfg.enable_latency_monitor =
        env_bool_opt("SHREDS_UDP_ENABLE_LATENCY").unwrap_or(cfg.enable_latency_monitor);
    cfg.strict_fec = strict_fec;
    cfg.strict_num_data = strict_num_data;
    cfg.strict_num_coding = strict_num_coding;
    cfg.slot_window_root = slot_window_root.or(cfg.slot_window_root);
    cfg.slot_window_max_future = slot_window_max_future;
    if let Some(ms) = evict_cooldown {
        cfg.evict_cooldown = ms;
    }
    if let Some(v) = warn_once_per_fec {
        cfg.warn_once_per_fec = v;
    }
    if let Some(v) = pump_min_lamports {
        cfg.pump_min_lamports = v;
    }

    cfg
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

/// Decode and prefilter a UDP datagram into a sanitized shred.
/// In `DataOnly` mode, coding packets return `None` before the decoder copies their payload.
pub async fn decode_udp_datagram(
    datagram: &UdpDatagram,
    state: &ShredsUdpState,
    cfg: &ShredsUdpConfig,
) -> Option<DecodedShred> {
    prefilter_shred(datagram, state, cfg).await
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

async fn insert_slot_data(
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

async fn ready_batch(state: &ShredsUdpState, shreds: Vec<Shred>) -> ShredReadyBatch {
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

/// What `process_ready_batch` did with one ready batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReadyBatchOutcome {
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

async fn process_ready_batch(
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

fn decode_shred(payload: &[u8]) -> Option<DecodedShred> {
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
                "shred received with trailing bytes slot={} ver={} fec_set={} recv_len={} canonical={} extra={} from={}",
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

fn decode_coding_header(shred: &Shred) -> Option<CodingHeaderInfo> {
    if !matches!(shred, Shred::ShredCode(_)) {
        return None;
    }
    let bytes = shred.payload().as_ref();
    if bytes.len() < COMMON_HEADER_LEN + CODING_HEADER_LEN {
        return None;
    }
    let num_data_shreds =
        u16::from_le_bytes([bytes[COMMON_HEADER_LEN], bytes[COMMON_HEADER_LEN + 1]]);
    let num_coding_shreds =
        u16::from_le_bytes([bytes[COMMON_HEADER_LEN + 2], bytes[COMMON_HEADER_LEN + 3]]);
    let position = u16::from_le_bytes([bytes[COMMON_HEADER_LEN + 4], bytes[COMMON_HEADER_LEN + 5]]);
    if num_data_shreds == 0 {
        return None;
    }
    let first_coding_index = shred.index().checked_sub(position as u32)?;

    Some(CodingHeaderInfo {
        num_data_shreds,
        num_coding_shreds,
        position,
        first_coding_index,
    })
}

fn summarize_coding_headers(code_shreds: &HashMap<u32, Shred>) -> CodingHeaderSummary {
    let mut summary = CodingHeaderSummary::default();
    let mut num_data = BTreeSet::new();
    let mut num_coding = BTreeSet::new();
    let mut first_indices = BTreeSet::new();

    for shred in code_shreds.values() {
        if let Some(header) = decode_coding_header(shred) {
            summary.parsed += 1;
            num_data.insert(header.num_data_shreds as usize);
            num_coding.insert(header.num_coding_shreds as usize);
            first_indices.insert(header.first_coding_index);
            if summary.positions_preview.len() < 8 {
                summary.positions_preview.push(header.position);
            }
        } else {
            summary.invalid += 1;
        }
    }

    summary.num_data_shreds = num_data.into_iter().collect();
    summary.num_coding_shreds = num_coding.into_iter().collect();
    summary.first_coding_indices = first_indices.into_iter().collect();
    summary
}

fn detail_action_priority(action: Option<&str>) -> u8 {
    match action {
        Some("buy") | Some("sell") => 2,
        Some("create") => 1,
        _ => 0,
    }
}

fn merge_mint_detail(current: &mut MintDetail, incoming: &MintDetail) {
    let current_priority = detail_action_priority(current.action);
    let incoming_priority = detail_action_priority(incoming.action);
    let current_is_create = matches!(current.action, Some("create"));
    let incoming_is_trade = matches!(incoming.action, Some("buy") | Some("sell"));
    let incoming_is_create = matches!(incoming.action, Some("create"));

    if incoming_is_create {
        // Prefer create over later trade classification; keep existing amounts.
        current.action = Some("create");
        if let Some(label) = incoming.label {
            current.label = Some(label);
        }
        // Keep amounts/names if already present; otherwise let the generic merge below fill them.
        if current.sol_amount.is_none() {
            current.sol_amount = incoming.sol_amount;
        }
        if current.token_amount.is_none() {
            current.token_amount = incoming.token_amount;
        }
        if current.name.is_none() {
            current.name = incoming.name.clone();
        }
        if current.symbol.is_none() {
            current.symbol = incoming.symbol.clone();
        }
        if current.uri.is_none() {
            current.uri = incoming.uri.clone();
        }
        return;
    } else if current_is_create && incoming_is_trade {
        // Keep create, but backfill amounts from the trade.
        if current.sol_amount.is_none() {
            current.sol_amount = incoming.sol_amount;
        }
        if current.token_amount.is_none() {
            current.token_amount = incoming.token_amount;
        }
        return;
    } else {
        if let Some(action) = incoming.action {
            if incoming_priority > current_priority || current.action.is_none() {
                current.action = Some(action);
            }
        }
        if let Some(label) = incoming.label {
            if current.label.is_none() || incoming_priority > current_priority {
                current.label = Some(label);
            }
        }
        if let Some(sol) = incoming.sol_amount {
            if current.sol_amount.is_none() || incoming_priority >= current_priority {
                current.sol_amount = Some(sol);
            }
        }
        if let Some(token) = incoming.token_amount {
            if current.token_amount.is_none() || incoming_priority >= current_priority {
                current.token_amount = Some(token);
            }
        }
    }

    if current.name.is_none() {
        current.name = incoming.name.clone();
    }
    if current.symbol.is_none() {
        current.symbol = incoming.symbol.clone();
    }
    if current.uri.is_none() {
        current.uri = incoming.uri.clone();
    }
}

fn filter_pump_details(details: &mut Vec<MintDetail>, pump_min_lamports: u64) {
    details.retain(|d| matches!(d.action, Some("buy") | Some("sell") | Some("create")));
    if pump_min_lamports == 0 {
        return;
    }
    details.retain(|d| match d.action {
        Some("buy") | Some("sell") => d
            .sol_amount
            .map(|amt| amt >= pump_min_lamports)
            .unwrap_or(false),
        // If create already carries the initial buy amounts (create/buy), apply the threshold too.
        Some("create") => d
            .sol_amount
            .map(|amt| amt >= pump_min_lamports)
            .unwrap_or(true),
        _ => false,
    });
}

pub fn collect_watch_events(
    slot: u64,
    txs: &[&VersionedTransaction],
    watch_cfg: &ProgramWatchConfig,
    pump_min_lamports: u64,
) -> Vec<WatchEvent> {
    let _ = pump_min_lamports;
    let mut events = Vec::new();
    for tx in txs {
        if let Some(hit) = detect_program_hit(tx, watch_cfg) {
            let mut detail_map: BTreeMap<Pubkey, MintDetail> = hit
                .mints
                .iter()
                .map(|m| {
                    let action = match m.label {
                        Some("pump:create") => Some("create"),
                        Some("pump:buy") => Some("buy"),
                        Some("pump:buy_exact") => Some("buy"),
                        Some("pump:sell") => Some("sell"),
                        Some("pump:trade") => Some("trade"),
                        _ => None,
                    };
                    (
                        m.mint,
                        MintDetail {
                            mint: m.mint,
                            label: m.label,
                            action,
                            token_amount: None,
                            sol_amount: None,
                            name: None,
                            symbol: None,
                            uri: None,
                        },
                    )
                })
                .collect();
            for d in &watch_cfg.detailers {
                for det in d.detail(tx, watch_cfg, &hit.mints) {
                    detail_map
                        .entry(det.mint)
                        .and_modify(|curr| merge_mint_detail(curr, &det))
                        .or_insert(det);
                }
            }
            if detail_map.is_empty() {
                continue;
            }
            let mut details: Vec<MintDetail> = detail_map.values().cloned().collect();
            details.sort_by_key(|a| a.mint);
            details.dedup_by(|a, b| a.mint == b.mint);
            events.push(WatchEvent { slot, hit, details });
        }
    }
    events
}

pub fn log_watch_events(
    slot: u64,
    txs: &[&VersionedTransaction],
    watch_cfg: &ProgramWatchConfig,
    log_watch_hits: bool,
    pump_min_lamports: u64,
) {
    if !log_watch_hits {
        return;
    }
    fn mint_priority(detail: &MintDetail) -> u8 {
        if let Some(action) = detail.action {
            if action == "create" {
                return 0;
            }
            if action == "trade" {
                return 1;
            }
        }
        if let Some(label) = detail.label {
            if label.starts_with("pump:") {
                return 2;
            }
        }
        10
    }

    for event in collect_watch_events(slot, txs, watch_cfg, pump_min_lamports) {
        let prefix = match (event.hit.program_hit, event.hit.authority_hit) {
            (true, true) => "🎯🐣",
            (true, false) => "🎯",
            (false, true) => "🐣",
            _ => "👀",
        };
        let mut details = event.details;
        filter_pump_details(&mut details, pump_min_lamports);
        details.sort_by(|a, b| {
            mint_priority(a)
                .cmp(&mint_priority(b))
                .then_with(|| a.mint.cmp(&b.mint))
        });
        details.dedup_by(|a, b| a.mint == b.mint);
        if details.is_empty() {
            continue;
        }
        if let Some(primary) = details.first() {
            let is_create =
                primary.action == Some("create") || primary.label == Some("pump:create");
            let base_kind = primary.action.or(primary.label).unwrap_or("unknown");
            let kind =
                if is_create && (primary.sol_amount.is_some() || primary.token_amount.is_some()) {
                    "create/buy"
                } else if is_create {
                    "create"
                } else {
                    base_kind
                };
            let missing_amounts = primary.sol_amount.is_none() && primary.token_amount.is_none();
            // Pump.fun instruction data includes SOL limits (max for buy/create, min for sell).
            // Exact-SOL buys use the precise input amount.
            enum SolLimit {
                Max,
                Min,
            }
            let is_pump = primary
                .label
                .map(|l| l.starts_with("pump:"))
                .unwrap_or(false);
            let is_buy_exact = primary.label == Some("pump:buy_exact");
            let sol_limit = if is_pump && primary.sol_amount.is_some() {
                match primary.action {
                    Some("buy") if !is_buy_exact => Some(SolLimit::Max),
                    Some("create") => Some(SolLimit::Max),
                    Some("sell") => Some(SolLimit::Min),
                    _ => None,
                }
            } else {
                None
            };
            let icon = if missing_amounts {
                "❓"
            } else if is_create {
                "🐣"
            } else {
                match primary.action {
                    Some("buy") => "🟢",
                    Some("sell") => "🔻",
                    _ => "🪙",
                }
            };
            let lamports_display = primary
                .sol_amount
                .map(|l| match sol_limit {
                    Some(SolLimit::Max) => format!("{} (max)", l),
                    Some(SolLimit::Min) => format!("{} (min)", l),
                    None => l.to_string(),
                })
                .unwrap_or_else(|| "-".to_string());
            let sol_display = primary
                .sol_amount
                .map(|lamports| {
                    let base = format!("{:.9}", lamports as f64 / 1_000_000_000_f64);
                    match sol_limit {
                        Some(SolLimit::Max) => format!("{} (max)", base),
                        Some(SolLimit::Min) => format!("{} (min)", base),
                        None => base,
                    }
                })
                .unwrap_or_else(|| "-".to_string());
            let token_amount_display = primary
                .token_amount
                .map(|t| t.to_string())
                .unwrap_or_else(|| "-".to_string());
            info!(
                "{} {}\n  slot: {}\n  sig: {}\n  mint: {}\n  kind: {}\n  lamports: {}\n  sol: {}\n  token_amount: {}",
                icon,
                prefix,
                slot,
                event.hit.signature,
                primary.mint,
                kind,
                lamports_display,
                sol_display,
                token_amount_display
            );
        } else {
            let mint = event
                .hit
                .mints
                .first()
                .map(|m| m.mint.to_string())
                .unwrap_or_else(|| "<unknown>".to_string());
            info!(
                "❓ {}\n  slot: {}\n  sig: {}\n  mint: {}\n  kind: unknown\n  lamports: -\n  sol: -\n  token_amount: -",
                prefix, slot, event.hit.signature, mint
            );
        }
    }
}

impl ShredBatch {
    fn update_required_data(&mut self, required: usize) {
        self.required_data = Some(self.required_data.map_or(required, |cur| cur.max(required)));
    }

    fn update_required_data_from_data(&mut self, required: usize) {
        self.required_data_from_data = Some(
            self.required_data_from_data
                .map_or(required, |cur| cur.max(required)),
        );
        self.update_required_data(required);
    }

    fn update_required_data_from_code(&mut self, required: usize) {
        self.required_data_from_code = Some(
            self.required_data_from_code
                .map_or(required, |cur| cur.max(required)),
        );
        self.update_required_data(required);
    }

    fn needs_recovery(&self, checked: bool) -> bool {
        let count = self.buffered();
        let data = self.data_shreds.len();
        if count < shred::DATA_SHREDS_PER_FEC_BLOCK
            || (!checked
                && (data >= shred::DATA_SHREDS_PER_FEC_BLOCK || self.code_shreds.is_empty()))
        {
            return false;
        }
        match &self.recovery {
            Recovery::Waiting => true,
            Recovery::Mixed(result) => {
                checked && data == shred::DATA_SHREDS_PER_FEC_BLOCK && result.get() == Some(&false)
            }
            Recovery::Finished => false,
        }
    }

    fn take_recovery_inputs(
        &mut self,
        checked: bool,
    ) -> Option<(Vec<Shred>, Option<Arc<OnceLock<bool>>>)> {
        if !self.needs_recovery(checked) {
            return None;
        }
        let inputs = self.data_shreds.values().chain(self.code_shreds.values());
        if inputs.clone().any(|shred| shred.check_simd0504().is_err()) {
            self.recovery = Recovery::Finished;
            return None;
        }
        let inputs = inputs.cloned().collect();
        let ticket = if self.data_shreds.len() == shred::DATA_SHREDS_PER_FEC_BLOCK || !checked {
            self.recovery = Recovery::Finished;
            None
        } else {
            let result = Arc::new(OnceLock::new());
            self.recovery = Recovery::Mixed(result.clone());
            Some(result)
        };
        Some((inputs, ticket))
    }

    fn accept_observation(&mut self, id: &FecCommitment, shred: &Shred) -> bool {
        if let Some(observed) = &mut self.observed {
            return observed.accepts(id, shred);
        }
        let mut observed = ObservedFec {
            commitment: id.clone(),
            data: Default::default(),
        };
        if !observed.accepts(id, shred) {
            return false;
        }
        self.observed = Some(observed);
        true
    }

    fn insert_data_shred(&mut self, shred: Shred, metrics: &ShredMetrics) -> bool {
        let index = shred.index();
        if let Some(existing) = self.data_shreds.get(&index) {
            if existing.payload() != shred.payload() {
                metrics.inc_duplicate_conflict();
            }
            self.dup_data += 1;
            return false;
        }
        if shred.data_complete() {
            self.data_complete_seen = true;
            self.update_required_data_from_data((index - shred.fec_set_index()) as usize + 1);
        }
        self.data_shreds.insert(index, shred);
        true
    }

    fn insert_code_shred(&mut self, shred: Shred, metrics: &ShredMetrics) -> bool {
        let Some(header) = decode_coding_header(&shred) else {
            return false;
        };
        if header.first_coding_index != shred.fec_set_index()
            || self
                .expected_num_data
                .is_some_and(|n| n != header.num_data_shreds)
            || self
                .expected_num_coding
                .is_some_and(|n| n != header.num_coding_shreds)
        {
            metrics.inc_fec_mismatch();
            return false;
        }
        let index = shred.index();
        if let Some(existing) = self.code_shreds.get(&index) {
            if existing.payload() != shred.payload() {
                metrics.inc_duplicate_conflict();
            }
            self.dup_code += 1;
            return false;
        }
        self.expected_first_coding_index = Some(header.first_coding_index);
        self.expected_num_data = Some(header.num_data_shreds);
        self.expected_num_coding = Some(header.num_coding_shreds);
        self.update_required_data_from_code(header.num_data_shreds as usize);
        self.code_shreds.insert(index, shred);
        true
    }

    fn status(&self, fec_set: u32) -> BatchStatus {
        let required = self.required_data;
        let mut missing = Vec::new();
        if let Some(req) = required {
            for idx in fec_set..(fec_set + req as u32) {
                if !self.data_shreds.contains_key(&idx) {
                    missing.push(idx);
                    if missing.len() >= 12 {
                        break;
                    }
                }
            }
        }
        let ranges = missing_ranges(fec_set, required, &self.data_shreds);
        BatchStatus {
            data_len: self.data_shreds.len(),
            code_len: self.code_shreds.len(),
            required_data: required,
            required_data_from_data: self.required_data_from_data,
            required_data_from_code: self.required_data_from_code,
            data_complete_seen: self.data_complete_seen,
            missing,
            missing_ranges: ranges,
            dup_data: self.dup_data,
            dup_code: self.dup_code,
            expected_first_coding_index: self.expected_first_coding_index,
            expected_num_data: self.expected_num_data,
            expected_num_coding: self.expected_num_coding,
            coding_summary: summarize_coding_headers(&self.code_shreds),
        }
    }
}

impl SlotDataBatch {
    #[cfg(test)]
    fn insert_data_shred(&mut self, shred: Shred, metrics: &ShredMetrics) -> Option<Vec<Shred>> {
        self.store_data_shred(shred, metrics, None, false);
        self.ready_segment()
    }

    fn store_data_shred(
        &mut self,
        shred: Shred,
        metrics: &ShredMetrics,
        commitment: Option<&FecCommitment>,
        rebuilt: bool,
    ) {
        let index = shred.index();
        if self.boundary.is_some_and(|done| index <= done) {
            return;
        }
        if let Some(id) = commitment {
            // Keep the commitment and layout with every retained slot fragment.
            // The independently bounded FEC diagnostics table may evict first.
            let observed = self
                .observed
                .entry(shred.fec_set_index())
                .or_insert_with(|| ObservedFec {
                    commitment: id.clone(),
                    data: Default::default(),
                });
            if !observed.accepts(id, &shred) {
                metrics.inc_fec_mismatch();
                return;
            }
        }
        if let Some(existing) = self.data_shreds.get(&index) {
            if existing.payload() != shred.payload() {
                metrics.inc_duplicate_conflict();
                // A fully checked rebuild is authoritative for the FEC; never
                // mix its data with stale unchecked pieces at the same indices.
                if !rebuilt {
                    return;
                }
            } else {
                return;
            }
        }
        if shred.data_complete() {
            self.data_complete_indices.insert(index);
        } else if rebuilt {
            self.data_complete_indices.remove(&index);
        }
        self.data_shreds.insert(index, shred);
    }

    fn ready_segment(&mut self) -> Option<Vec<Shred>> {
        let base = self.boundary.map_or(0, |index| index.saturating_add(1));
        let mut start = base;

        for &complete in self.data_complete_indices.range(base..) {
            // BTreeMap keys are unique. This range is contiguous exactly when
            // it contains as many keys as there are possible indices.
            let expected = (complete - start) as usize + 1;
            if self.data_shreds.len() >= expected
                && self.data_shreds.range(start..=complete).count() == expected
            {
                let mut selected = self.data_shreds.split_off(&start);
                self.data_shreds = selected.split_off(&(complete + 1));
                self.data_complete_indices = self.data_complete_indices.split_off(&(complete + 1));
                self.observed = self.observed.split_off(&(complete + 1));
                self.boundary = Some(complete);
                return Some(selected.into_values().collect());
            }
            start = complete + 1;
        }
        // A later end marker alone is insufficient reason to discard a gap:
        // reordered data or parity can still unlock both segments.
        None
    }
}

fn format_status(slot: u64, version: u16, fec_set: u32, st: &BatchStatus) -> String {
    format!(
        "slot={} ver={} fec_set={} have_data={} code={} required_data={:?} required_data_from_data={:?} required_data_from_code={:?} data_complete_seen={} missing_preview={:?} missing_ranges={:?} dup_data={} dup_code={} expected_first_coding_index={:?} expected_num_data={:?} expected_num_coding={:?} coding_summary={}",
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

fn missing_ranges(
    fec_set: u32,
    required: Option<usize>,
    data_shreds: &HashMap<u32, Shred>,
) -> Vec<(u32, u32)> {
    let Some(req) = required else {
        return Vec::new();
    };
    let mut ranges = Vec::new();
    let mut start: Option<u32> = None;
    let mut last_missing: Option<u32> = None;
    for idx in fec_set..(fec_set + req as u32) {
        if data_shreds.contains_key(&idx) {
            if let (Some(s), Some(e)) = (start.take(), last_missing.take()) {
                ranges.push((s, e));
                if ranges.len() >= 6 {
                    return ranges;
                }
            }
        } else {
            if start.is_none() {
                start = Some(idx);
            }
            last_missing = Some(idx);
        }
    }
    if let (Some(s), Some(e)) = (start, last_missing) {
        ranges.push((s, e));
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;
    use solana_entry::entry::Entry;
    use solana_hash::Hash;
    use solana_keypair::Keypair;
    use solana_ledger::shred::{ProcessShredsStats, ReedSolomonCache, Shredder};

    /// The SDK's decoding of a shred Agave's `Shredder` made.
    fn from_ledger(shred: solana_ledger::shred::Shred) -> Shred {
        Shred::new_from_serialized_shred(shred.payload().to_vec()).expect("Agave's shred decodes")
    }

    #[test]
    fn recovery_mode_requires_an_explicit_supported_value() {
        assert_eq!(
            "recover".parse::<RecoveryMode>().unwrap(),
            RecoveryMode::default()
        );
        assert_eq!(
            "data-only".parse::<RecoveryMode>().unwrap(),
            RecoveryMode::DataOnly
        );
        for value in ["", "false", "dataonly"] {
            assert!(value.parse::<RecoveryMode>().is_err(), "{value:?}");
        }
        let cfg = ShredsUdpConfig {
            require_code_match: true,
            ..Default::default()
        };
        assert!(ShredsUdpState::new_with_recovery_mode(
            &cfg,
            ShredValidation::default(),
            RecoveryMode::DataOnly,
        )
        .is_err());
        assert_eq!(
            ShredsUdpState::new(&cfg).recovery_mode(),
            RecoveryMode::Recover
        );
    }

    #[tokio::test]
    async fn data_only_ignores_decoded_coding_and_rejects_checked_policy_before_buffering() {
        let agave = Shredder::new(8, 7, 0, 42).unwrap();
        let shreds = agave.make_merkle_shreds_from_entries(
            &Keypair::new(),
            &[Entry::new(&Hash::default(), 1, vec![])],
            true,
            Hash::default(),
            0,
            0,
            &ReedSolomonCache::default(),
            &mut ProcessShredsStats::default(),
        );
        let cfg = ShredsUdpConfig::default();
        let state = ShredsUdpState::new_with_recovery_mode(
            &cfg,
            ShredValidation::default(),
            RecoveryMode::DataOnly,
        )
        .unwrap();
        for shred in shreds {
            let shred = from_ledger(shred);
            let raw = UdpDatagram {
                payload: shred.payload().to_vec(),
                received_at: Instant::now(),
                from: "127.0.0.1:8001".parse().unwrap(),
            };
            // A custom caller can bypass the state's UDP prefilter entirely.
            let decoded = decode_shred(&raw.payload).unwrap();
            let outcome = insert_shred(
                decoded,
                &raw,
                &state,
                &cfg,
                &DeshredPolicy {
                    require_code_match: shred.is_data(),
                },
            )
            .await;
            if shred.is_data() {
                assert!(
                    matches!(outcome, ShredInsertOutcome::Deferred { reason, .. }
                    if reason == DATA_ONLY_CODE_MATCH_ERROR)
                );
            } else {
                assert!(decode_udp_datagram(&raw, &state, &cfg).await.is_none());
                assert!(matches!(outcome, ShredInsertOutcome::Skipped));
            }
        }
        assert!(state.recent.lock().await.require_code_match.is_none());
        assert!(state.shred_buffer.lock().await.entries.is_empty());
        assert!(state.slot_data_buffer.lock().await.entries.is_empty());
    }

    #[test]
    fn deshred_decodes_agave_wincode_entries() {
        let keypair = Keypair::new();
        let entries = vec![Entry::new(&Hash::default(), 1, vec![])];
        let shredder = Shredder::new(2, 1, 0, 42).expect("create shredder");
        let mut stats = ProcessShredsStats::default();
        let reed_solomon_cache = ReedSolomonCache::default();
        let shreds: Vec<_> = shredder
            .make_merkle_shreds_from_entries(
                &keypair,
                &entries,
                true,
                Hash::default(),
                0,
                0,
                &reed_solomon_cache,
                &mut stats,
            )
            .into_iter()
            .map(from_ledger)
            .filter(Shred::is_data)
            .collect();

        let decoded = deshred_shreds_to_entries(&shreds).expect("decode entries");

        assert_eq!(decoded, entries);
    }

    #[test]
    fn slot_data_batch_decodes_segments_across_fec_sets() {
        let keypair = Keypair::new();
        let entries = vec![Entry::new(&Hash::default(), 1, vec![]); 4096];
        let shredder = Shredder::new(2, 1, 0, 42).expect("create shredder");
        let mut stats = ProcessShredsStats::default();
        let reed_solomon_cache = ReedSolomonCache::default();
        let data_shreds: Vec<_> = shredder
            .make_merkle_shreds_from_entries(
                &keypair,
                &entries,
                true,
                Hash::default(),
                0,
                0,
                &reed_solomon_cache,
                &mut stats,
            )
            .into_iter()
            .map(from_ledger)
            .filter(Shred::is_data)
            .collect();
        let fec_sets: BTreeSet<_> = data_shreds.iter().map(Shred::fec_set_index).collect();
        assert!(
            fec_sets.len() > 1,
            "test data should span multiple FEC sets"
        );

        let metrics = ShredMetrics::default();
        let mut batch = SlotDataBatch::default();
        let mut ready = None;
        for shred in data_shreds {
            ready = batch.insert_data_shred(shred, &metrics);
            if ready.is_some() {
                break;
            }
        }

        let shreds = ready.expect("complete slot data segment");
        assert_eq!(shreds.first().map(Shred::index), Some(0));
        assert!(shreds.last().is_some_and(Shred::data_complete));

        let decoded = deshred_shreds_to_entries(&shreds).expect("decode entries");
        assert_eq!(decoded, entries);
    }

    #[test]
    fn slot_data_batch_skips_incomplete_leading_segment() {
        let keypair = Keypair::new();
        let first_entries = vec![Entry::new(&Hash::default(), 1, vec![]); 256];
        let second_entries = vec![Entry::new(&Hash::default(), 2, vec![]); 256];
        let shredder = Shredder::new(3, 1, 0, 42).expect("create shredder");
        let mut stats = ProcessShredsStats::default();
        let reed_solomon_cache = ReedSolomonCache::default();
        let first_data: Vec<_> = shredder
            .make_merkle_shreds_from_entries(
                &keypair,
                &first_entries,
                false,
                Hash::default(),
                0,
                0,
                &reed_solomon_cache,
                &mut stats,
            )
            .into_iter()
            .map(from_ledger)
            .filter(Shred::is_data)
            .collect();
        let next_index = first_data.last().map_or(0, |shred| shred.index() + 1);
        let second_data: Vec<_> = shredder
            .make_merkle_shreds_from_entries(
                &keypair,
                &second_entries,
                true,
                Hash::default(),
                next_index,
                0,
                &reed_solomon_cache,
                &mut stats,
            )
            .into_iter()
            .map(from_ledger)
            .filter(Shred::is_data)
            .collect();

        let metrics = ShredMetrics::default();
        let mut batch = SlotDataBatch::default();
        let mut ready = None;
        for shred in first_data.into_iter().skip(1).chain(second_data.clone()) {
            ready = batch.insert_data_shred(shred, &metrics);
            if ready.is_some() {
                break;
            }
        }

        let shreds = ready.expect("second complete segment");
        assert_eq!(shreds.first().map(Shred::index), Some(next_index));
        assert_eq!(
            shreds.last().map(Shred::index),
            second_data.last().map(Shred::index)
        );

        let decoded = deshred_shreds_to_entries(&shreds).expect("decode entries");
        assert_eq!(decoded, second_entries);
    }

    fn make_detail(
        mint: Pubkey,
        action: Option<&'static str>,
        label: Option<&'static str>,
        sol_amount: Option<u64>,
    ) -> MintDetail {
        MintDetail {
            mint,
            label,
            action,
            sol_amount,
            token_amount: None,
            name: None,
            symbol: None,
            uri: None,
        }
    }

    #[test]
    fn merge_keeps_create_and_backfills_buy_amounts() {
        let mint = Pubkey::new_from_array([1u8; 32]);
        let mut current = make_detail(mint, Some("create"), Some("pump:create"), None);
        let incoming = MintDetail {
            token_amount: Some(42),
            ..make_detail(mint, Some("buy"), Some("pump:buy"), Some(200))
        };

        merge_mint_detail(&mut current, &incoming);

        assert_eq!(current.action, Some("create"));
        assert_eq!(current.label, Some("pump:create"));
        assert_eq!(current.sol_amount, Some(200));
        assert_eq!(current.token_amount, Some(42));
    }

    #[test]
    fn filter_drops_trade_and_small_buys() {
        let mint_buy_small = Pubkey::new_from_array([2u8; 32]);
        let mint_buy_large = Pubkey::new_from_array([3u8; 32]);
        let mint_create = Pubkey::new_from_array([4u8; 32]);
        let mint_trade = Pubkey::new_from_array([5u8; 32]);

        let mut details = vec![
            make_detail(mint_buy_small, Some("buy"), Some("pump:buy"), Some(50)),
            make_detail(mint_buy_large, Some("buy"), Some("pump:buy"), Some(200)),
            make_detail(mint_create, Some("create"), Some("pump:create"), None),
            make_detail(mint_trade, Some("trade"), Some("pump:trade"), None),
        ];

        filter_pump_details(&mut details, 100);

        assert!(details
            .iter()
            .all(|d| matches!(d.action, Some("buy") | Some("sell") | Some("create"))));
        assert!(details.iter().any(|d| d.mint == mint_create));
        assert!(details.iter().any(|d| d.mint == mint_buy_large));
        assert!(!details.iter().any(|d| d.mint == mint_buy_small));
        assert!(!details.iter().any(|d| d.mint == mint_trade));
    }
    #[tokio::test]
    async fn udp_receiver_reports_markers_by_kind_and_keeps_following_entry_batches() {
        use solana_entry::block_component::{BlockComponent, BlockFooterV1, UpdateParentV1};

        let keypair = Keypair::new();
        let shredder = Shredder::new(2, 1, 0, 42).expect("create shredder");
        let mut stats = ProcessShredsStats::default();
        let reed_solomon_cache = ReedSolomonCache::default();
        let entries_a = vec![Entry::new(&Hash::default(), 1, vec![]); 3];
        let entries_b = vec![Entry::new(&Hash::default(), 2, vec![]); 5];
        let header = BlockComponent::new_block_header(1, Hash::new_from_array([0x11; 32]));
        let update_parent = BlockComponent::new_block_marker(
            VersionedBlockMarker::from_update_parent(UpdateParentV1 {
                new_parent_slot: 0,
                new_parent_block_id: Hash::new_from_array([0x22; 32]),
            }),
        );
        let footer = BlockComponent::new_block_marker(VersionedBlockMarker::from_block_footer(
            BlockFooterV1 {
                bank_hash: Hash::new_from_array([0x33; 32]),
                block_producer_time_nanos: 1_700_000_000_000_000_000,
                block_user_agent: b"agave".to_vec(),
                block_final_cert: None,
                skip_reward_cert: None,
                notar_reward_cert: None,
            },
        ));

        #[derive(Default)]
        struct SlotShreds {
            data: Vec<Shred>,
            next_data_index: u32,
            next_code_index: u32,
        }
        impl SlotShreds {
            fn push(&mut self, shreds: impl IntoIterator<Item = solana_ledger::shred::Shred>) {
                for shred in shreds.into_iter().map(from_ledger) {
                    if shred.is_data() {
                        self.next_data_index = self.next_data_index.max(shred.index() + 1);
                        self.data.push(shred);
                    } else {
                        self.next_code_index = self.next_code_index.max(shred.index() + 1);
                    }
                }
            }
        }

        let mut slot = SlotShreds::default();
        slot.push(shredder.make_merkle_shreds_from_component(
            &keypair,
            &header,
            false,
            Hash::default(),
            slot.next_data_index,
            slot.next_code_index,
            &reed_solomon_cache,
            &mut stats,
        ));
        slot.push(
            shredder
                .make_shreds_from_data_slice(
                    &keypair,
                    &[0u8; 8],
                    false,
                    Hash::default(),
                    slot.next_data_index,
                    slot.next_code_index,
                    &reed_solomon_cache,
                    &mut stats,
                )
                .expect("shred the empty entry batch"),
        );
        slot.push(shredder.make_merkle_shreds_from_entries(
            &keypair,
            &entries_a,
            false,
            Hash::default(),
            slot.next_data_index,
            slot.next_code_index,
            &reed_solomon_cache,
            &mut stats,
        ));
        slot.push(shredder.make_merkle_shreds_from_component(
            &keypair,
            &update_parent,
            false,
            Hash::default(),
            slot.next_data_index,
            slot.next_code_index,
            &reed_solomon_cache,
            &mut stats,
        ));
        slot.push(shredder.make_merkle_shreds_from_entries(
            &keypair,
            &entries_b,
            false,
            Hash::default(),
            slot.next_data_index,
            slot.next_code_index,
            &reed_solomon_cache,
            &mut stats,
        ));
        slot.push(shredder.make_merkle_shreds_from_component(
            &keypair,
            &footer,
            true,
            Hash::default(),
            slot.next_data_index,
            slot.next_code_index,
            &reed_solomon_cache,
            &mut stats,
        ));

        let cfg = ShredsUdpConfig::default();
        let state = ShredsUdpState::new(&cfg);
        let policy = DeshredPolicy {
            require_code_match: false,
        };
        let watch_cfg = Arc::new(cfg.watch_config());
        let from: std::net::SocketAddr = "127.0.0.1:8001".parse().unwrap();

        let mut outcomes = Vec::new();
        for shred in slot.data {
            let datagram = UdpDatagram {
                payload: shred.payload().as_ref().to_vec(),
                received_at: Instant::now(),
                from,
            };
            let decoded = decode_udp_datagram(&datagram, &state, &cfg)
                .await
                .expect("prefilter accepts the data shred");
            if let ShredInsertOutcome::Ready(ready) =
                insert_shred(decoded, &datagram, &state, &cfg, &policy).await
            {
                outcomes.push(process_ready_batch(ready, &state, &cfg, watch_cfg.clone()).await);
            }
        }

        assert_eq!(
            outcomes,
            vec![
                ReadyBatchOutcome::Marker(BlockMarkerKind::BlockHeader),
                ReadyBatchOutcome::Entries(0),
                ReadyBatchOutcome::Entries(entries_a.len()),
                ReadyBatchOutcome::Marker(BlockMarkerKind::UpdateParent),
                ReadyBatchOutcome::Entries(entries_b.len()),
                ReadyBatchOutcome::Marker(BlockMarkerKind::BlockFooter),
            ]
        );
        let metrics = state.metrics();
        for (kind, expected) in [
            (BlockMarkerKind::BlockHeader, 1),
            (BlockMarkerKind::UpdateParent, 1),
            (BlockMarkerKind::BlockFooter, 1),
            (BlockMarkerKind::GenesisCertificate, 0),
            (BlockMarkerKind::Unknown, 0),
        ] {
            assert_eq!(metrics.block_marker_count(kind), expected, "{kind:?}");
        }
        assert_eq!(metrics.entry_decode_failed.load(Ordering::Relaxed), 0);
        assert!(state.recent.lock().await.suppressed.entries.is_empty());
    }

    #[test]
    fn describe_does_not_log_the_rpc_credential() {
        let cfg = ShredsUdpConfig {
            rpc_endpoint: "https://edge.erpc.global?api-key=SECRET".to_string(),
            ..ShredsUdpConfig::default()
        };
        let described = cfg.describe();
        assert!(
            !described.contains("SECRET"),
            "the RPC credential reached the log line: {described}"
        );
        assert!(
            described.contains("rpc=https://edge.erpc.global/…"),
            "{described}"
        );
    }

    #[tokio::test]
    async fn completed_fec_sets_are_skipped_for_exactly_their_ttl() {
        let keypair = Keypair::new_from_array([9; 32]);
        let shredder = Shredder::new(10, 9, 0, 42).expect("shredder");
        let shred = shredder
            .make_merkle_shreds_from_entries(
                &keypair,
                &[Entry::new(&Hash::default(), 1, vec![])],
                true,
                Hash::default(),
                0,
                0,
                &ReedSolomonCache::default(),
                &mut ProcessShredsStats::default(),
            )
            .into_iter()
            .map(from_ledger)
            .find(Shred::is_data)
            .expect("a data shred");
        let cfg = ShredsUdpConfig {
            completed_ttl: Duration::from_millis(50),
            ..ShredsUdpConfig::default()
        };
        let state = ShredsUdpState::new(&cfg);
        let policy = DeshredPolicy {
            require_code_match: false,
        };
        let datagram = UdpDatagram {
            payload: shred.payload().as_ref().to_vec(),
            received_at: Instant::now(),
            from: "127.0.0.1:8001".parse().unwrap(),
        };
        let key = FecKey {
            slot: shred.slot(),
            version: shred.version(),
            fec_set: shred.fec_set_index(),
        };
        let insert = || async {
            let decoded = decode_udp_datagram(&datagram, &state, &cfg)
                .await
                .expect("prefilter accepts the shred");
            insert_shred(decoded, &datagram, &state, &cfg, &policy).await
        };

        state.mark_completed(key).await;
        assert!(
            matches!(insert().await, ShredInsertOutcome::Skipped),
            "a shred of a completed FEC set within its TTL must be skipped"
        );
        // Past the TTL, before the next prune (every 250 ms): the entry's own age decides.
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(
            !matches!(insert().await, ShredInsertOutcome::Skipped),
            "a shred must be accepted once the completed entry is older than its TTL"
        );
    }

    #[tokio::test]
    async fn segment_cleanup_covers_every_fec_in_the_component() {
        let agave = Shredder::new(8, 7, 0, 42).unwrap();
        let data: Vec<_> = agave
            .make_merkle_shreds_from_entries(
                &Keypair::new(),
                &vec![Entry::new(&Hash::default(), 1, vec![]); 2000],
                true,
                Hash::default(),
                0,
                0,
                &ReedSolomonCache::default(),
                &mut ProcessShredsStats::default(),
            )
            .into_iter()
            .map(from_ledger)
            .filter(Shred::is_data)
            .collect();
        let fec_count = data.len() / shred::DATA_SHREDS_PER_FEC_BLOCK;
        assert!(fec_count > 1);
        for success in [true, false] {
            let cfg = ShredsUdpConfig::default();
            let state = ShredsUdpState::new_with_validation(&cfg, ShredValidation::default());
            let policy = DeshredPolicy {
                require_code_match: false,
            };
            let mut ready = None;
            for s in &data {
                let raw = UdpDatagram {
                    payload: s.payload().to_vec(),
                    received_at: Instant::now(),
                    from: "127.0.0.1:8001".parse().unwrap(),
                };
                let decoded = decode_udp_datagram(&raw, &state, &cfg).await.unwrap();
                if let ShredInsertOutcome::Ready(segment) =
                    insert_shred(decoded, &raw, &state, &cfg, &policy).await
                {
                    ready = Some(segment);
                }
            }
            let ready = ready.unwrap();
            if success {
                state.complete_segment(&ready).await;
            } else {
                state.suppress_segment(&ready).await;
            }
            assert_eq!(state.shred_buffer.lock().await.resident, 0);
            let recent = state.recent.lock().await;
            let history = if success {
                &recent.completed
            } else {
                &recent.suppressed
            };
            assert_eq!(history.entries.len(), fec_count);
        }
    }

    #[test]
    fn recovery_runs_only_for_missing_data_or_an_unchecked_full_set() {
        let agave = Shredder::new(8, 7, 0, 42).unwrap();
        let mut shreds: Vec<_> = agave
            .make_merkle_shreds_from_entries(
                &Keypair::new(),
                &vec![Entry::new(&Hash::default(), 1, vec![]); 2000],
                true,
                Hash::default(),
                0,
                0,
                &ReedSolomonCache::default(),
                &mut ProcessShredsStats::default(),
            )
            .into_iter()
            .map(from_ledger)
            .filter(|s| s.fec_set_index() == 0)
            .collect();
        shreds.sort_by_key(|s| (s.is_code(), s.index()));
        assert!(!shreds[31].data_complete());
        let metrics = ShredMetrics::default();
        let mut batch = ShredBatch::default();
        for shred in &shreds[..32] {
            batch.insert_data_shred(shred.clone(), &metrics);
        }
        for shred in &shreds[32..] {
            batch.insert_code_shred(shred.clone(), &metrics);
            assert!(!batch.needs_recovery(false), "late parity after all data");
        }
        for success in [true, false] {
            let mut batch = ShredBatch::default();
            for shred in &shreds[..31] {
                batch.insert_data_shred(shred.clone(), &metrics);
            }
            batch.insert_code_shred(shreds[32].clone(), &metrics);
            let (_, ticket) = batch.take_recovery_inputs(true).unwrap();
            ticket.unwrap().set(success).unwrap();
            batch.insert_data_shred(shreds[31].clone(), &metrics);
            let retry = batch.take_recovery_inputs(true);
            assert_eq!(retry.is_some(), !success);
            if let Some((inputs, retry_ticket)) = retry {
                assert_eq!(inputs.len(), 33, "revalidate the received parity");
                assert!(retry_ticket.is_none());
            }
            assert!(batch.take_recovery_inputs(true).is_none());
        }
    }

    #[tokio::test]
    async fn evicting_fec_status_cannot_mix_roots_in_a_retained_slot() {
        let agave = Shredder::new(8, 7, 0, 42).unwrap();
        let cache = ReedSolomonCache::default();
        let make = |hashes| {
            let mut shreds: Vec<_> = agave
                .make_merkle_shreds_from_entries(
                    &Keypair::new(),
                    &[Entry::new(&Hash::default(), hashes, vec![])],
                    true,
                    Hash::default(),
                    0,
                    0,
                    &cache,
                    &mut ProcessShredsStats::default(),
                )
                .into_iter()
                .map(from_ledger)
                .filter(Shred::is_data)
                .collect();
            shreds.sort_by_key(Shred::index);
            shreds
        };
        let a = make(1);
        let b = make(2);
        let cfg = ShredsUdpConfig::default();
        for mode in [RecoveryMode::DataOnly, RecoveryMode::Recover] {
            let state = ShredsUdpState::new_with_recovery_mode(
                &cfg,
                ShredValidation {
                    strict_fec_from: Some(0),
                    ..Default::default()
                },
                mode,
            )
            .unwrap();
            let policy = DeshredPolicy {
                require_code_match: false,
            };
            for (i, s) in a[..1].iter().chain(&b[1..]).enumerate() {
                let raw = UdpDatagram {
                    payload: s.payload().to_vec(),
                    received_at: Instant::now(),
                    from: "127.0.0.1:8001".parse().unwrap(),
                };
                if i == 0 {
                    let mut wrong_proof_height = raw.clone();
                    wrong_proof_height.payload[64] -= 1;
                    assert!(decode_udp_datagram(&wrong_proof_height, &state, &cfg)
                        .await
                        .is_none());
                }
                let decoded = decode_udp_datagram(&raw, &state, &cfg).await.unwrap();
                assert!(!matches!(
                    insert_shred(decoded, &raw, &state, &cfg, &policy).await,
                    ShredInsertOutcome::Ready(_)
                ));
                if i == 0 {
                    state
                        .remove_batch(&FecKey {
                            slot: 8,
                            version: 42,
                            fec_set: 0,
                        })
                        .await;
                }
            }
            let slots = state.slot_data_buffer.lock().await;
            assert_eq!(slots.entries.values().next().unwrap().data_shreds.len(), 1);
        }
    }

    #[tokio::test]
    async fn early_observation_beats_the_recovery_threshold() {
        let cfg = ShredsUdpConfig::default();
        let state = ShredsUdpState::new_with_validation(&cfg, ShredValidation::default());
        let policy = DeshredPolicy {
            require_code_match: false,
        };
        let shreds = Shredder::new(8, 7, 0, 42)
            .unwrap()
            .make_merkle_shreds_from_entries(
                &Keypair::new(),
                &[Entry::new(&Hash::default(), 1, vec![])],
                false,
                Hash::default(),
                0,
                0,
                &ReedSolomonCache::default(),
                &mut ProcessShredsStats::default(),
            );
        let data = shreds
            .iter()
            .find(|shred| shred.is_data() && shred.index() == 0)
            .unwrap();
        let mut packets: Vec<_> = shreds
            .iter()
            .filter(|shred| shred.is_code())
            .take(31)
            .map(|shred| shred.payload().to_vec())
            .collect();
        let mut early = data.payload().to_vec();
        // Historical observation mode permits a short batch ending at index 0.
        early[85] |= shred::FLAG_DATA_COMPLETE_SHRED;
        packets.push(early);
        for (i, payload) in packets.into_iter().enumerate() {
            let raw = UdpDatagram {
                payload,
                received_at: Instant::now(),
                from: "127.0.0.1:8001".parse().unwrap(),
            };
            let decoded = decode_udp_datagram(&raw, &state, &cfg).await.unwrap();
            let ready = insert_shred(decoded, &raw, &state, &cfg, &policy).await;
            assert_eq!(matches!(ready, ShredInsertOutcome::Ready(_)), i == 31);
        }
        let batches = state.shred_buffer.lock().await;
        assert!(matches!(
            batches.entries.values().next().unwrap().recovery,
            Recovery::Waiting
        ));
    }

    /// Throughput of the UDP pipeline (decode, insert, deshred) on realistic slots: 20
    /// FEC sets of 32 data and 32 coding shreds per slot, data then coding, in order.
    ///
    /// `cargo test -p solana-stream-sdk --features udp --release --lib -- --ignored \
    ///   --nocapture bench_udp_pipeline`
    #[tokio::test]
    #[ignore]
    async fn bench_udp_pipeline() {
        const SLOTS: u64 = 300;
        let keypair = Keypair::new_from_array([7; 32]);
        let reed_solomon_cache = ReedSolomonCache::default();
        let mut stats = ProcessShredsStats::default();
        // ~640 KB of tick entries per slot gives 20 FEC sets of 32 data shreds.
        let entries: Vec<Entry> = (0..13_000)
            .map(|_| Entry::new(&Hash::default(), 1, vec![]))
            .collect();
        let mut datagrams = Vec::new();
        let from: std::net::SocketAddr = "127.0.0.1:8001".parse().unwrap();
        let base = 400_000_000u64;
        for slot in base..base + SLOTS {
            let shredder = Shredder::new(slot, slot - 1, 0, 42).expect("shredder");
            let shreds = shredder.make_merkle_shreds_from_entries(
                &keypair,
                &entries,
                true,
                Hash::default(),
                0,
                0,
                &reed_solomon_cache,
                &mut stats,
            );
            let (data, code): (Vec<_>, Vec<_>) = shreds
                .into_iter()
                .map(from_ledger)
                .partition(Shred::is_data);
            for shred in data.into_iter().chain(code) {
                datagrams.push(UdpDatagram {
                    payload: shred.payload().as_ref().to_vec(),
                    received_at: Instant::now(),
                    from,
                });
            }
        }

        let cfg = ShredsUdpConfig::default();
        let policy = DeshredPolicy {
            require_code_match: false,
        };
        let watch_cfg = Arc::new(cfg.watch_config());
        let mut runs = Vec::new();
        let (mut ready, mut entries_out) = (0usize, 0usize);
        for _ in 0..5 {
            let state = ShredsUdpState::new(&cfg);
            (ready, entries_out) = (0, 0);
            let started = std::time::Instant::now();
            for datagram in &datagrams {
                let Some(decoded) = decode_udp_datagram(datagram, &state, &cfg).await else {
                    continue;
                };
                if let ShredInsertOutcome::Ready(batch) =
                    insert_shred(decoded, datagram, &state, &cfg, &policy).await
                {
                    ready += 1;
                    if let ReadyBatchOutcome::Entries(n) =
                        process_ready_batch(batch, &state, &cfg, watch_cfg.clone()).await
                    {
                        entries_out += n;
                    }
                }
            }
            runs.push(started.elapsed().as_nanos() as f64 / datagrams.len() as f64);
        }
        runs.sort_by(f64::total_cmp);
        println!(
            "udp pipeline: {} datagrams ({} slots), 5 runs: median {:.0} ns/datagram ({:.0}k datagrams/s), min {:.0}, max {:.0}; {} ready batches, {} entries",
            datagrams.len(),
            SLOTS,
            runs[2],
            1e6 / runs[2],
            runs[0],
            runs[4],
            ready,
            entries_out,
        );
        assert!(entries_out > 0, "the bench decoded no entries");
    }
}
