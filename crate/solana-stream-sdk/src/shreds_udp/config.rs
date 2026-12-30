//! What a receiver can be told.

use super::env::{
    apply_env_overrides, load_config_file, load_config_str, resolve_config_path,
    ShredsUdpConfigFile,
};
use crate::txn::{default_token_program_ids, parse_pubkeys, ProgramWatchConfig};
use log::{info, warn};
use solana_pubkey::Pubkey;
use std::{env, path::Path, time::Duration};

pub const DEFAULT_BIND_ADDR: &str = "0.0.0.0:10001";
pub const DEFAULT_RPC_ENDPOINT: &str = "https://api.mainnet-beta.solana.com";
// pump.fun program (sample)
pub const DEFAULT_WATCH_PROGRAM_ID: &str = "6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P";
// pump.fun mint authority (sample)
pub const DEFAULT_WATCH_AUTHORITY: &str = "TSLvdd1pWpHVjahSpsvCXUbgwsL3JAcvokwaKt1eokM";
pub const DEFAULT_COMPLETED_TTL: Duration = Duration::from_secs(30);
pub const DEFAULT_MAX_FUTURE_SLOT: u64 = 512;
pub const DEFAULT_STRICT_NUM_DATA: u16 = 32;
pub const DEFAULT_STRICT_NUM_CODING: u16 = 32;
pub const DEFAULT_EVICT_COOLDOWN: Duration = Duration::from_millis(300);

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

    pub(super) fn env_override_pubkeys(primary_var: &str, legacy_var: &str) -> Option<Vec<Pubkey>> {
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
            concat!(
                "bind_addr={} rpc={} slot_window_root={:?} max_future={} ",
                "strict_fec={} num_data={} num_coding={} require_code_match={} ",
                "log_raw={} log_shreds={} log_entries={} log_deshred_attempts={} ",
                "evict_cooldown_ms={} completed_ttl_ms={} warn_once_per_fec={} ",
                "pump_min_lamports={}",
            ),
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
