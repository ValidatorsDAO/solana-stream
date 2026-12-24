//! The configuration from files and the environment.

use super::config::{ShredsUdpConfig, DEFAULT_WATCH_AUTHORITY, DEFAULT_WATCH_PROGRAM_ID};
use crate::txn::{default_token_program_ids, parse_pubkeys};
use serde::Deserialize;
use solana_pubkey::Pubkey;
use std::{
    collections::HashSet,
    env, fs,
    path::{Path, PathBuf},
    time::Duration,
};

pub(super) fn resolve_config_path(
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

pub(super) fn env_bool_opt(name: &str) -> Option<bool> {
    env::var(name).ok().and_then(|v| {
        let v = v.to_ascii_lowercase();
        match v.as_str() {
            "1" | "true" | "yes" | "on" => Some(true),
            "0" | "false" | "no" | "off" => Some(false),
            _ => None,
        }
    })
}

pub(super) fn env_parse_u64(name: &str) -> Option<u64> {
    env::var(name).ok().and_then(|v| v.parse::<u64>().ok())
}

pub(super) fn env_parse_u16(name: &str) -> Option<u16> {
    env::var(name).ok().and_then(|v| v.parse::<u16>().ok())
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct ShredsUdpConfigFile {
    pub(super) bind_addr: Option<String>,
    pub(super) rpc_endpoint: Option<String>,
    pub(super) log_raw: Option<bool>,
    pub(super) log_shreds: Option<bool>,
    pub(super) log_entries: Option<bool>,
    pub(super) log_deshred_attempts: Option<bool>,
    pub(super) log_deshred_errors: Option<bool>,
    pub(super) require_code_match: Option<bool>,
    pub(super) skip_vote_sigs: Option<bool>,
    pub(super) log_watch_hits: Option<bool>,
    pub(super) log_deferred: Option<bool>,
    pub(super) watch_program_ids: Option<String>,
    pub(super) watch_authorities: Option<String>,
    pub(super) token_program_ids: Option<String>,
    pub(super) completed_ttl_ms: Option<u64>,
    pub(super) enable_latency_monitor: Option<bool>,
    pub(super) strict_fec: Option<bool>,
    pub(super) strict_num_data: Option<u16>,
    pub(super) strict_num_coding: Option<u16>,
    pub(super) slot_window_root: Option<u64>,
    pub(super) slot_window_max_future: Option<u64>,
    pub(super) evict_cooldown_ms: Option<u64>,
    pub(super) warn_once_per_fec: Option<bool>,
    pub(super) pump_min_lamports: Option<u64>,
}

pub(super) fn load_config_file(path: &Path) -> Option<ShredsUdpConfigFile> {
    let raw = fs::read_to_string(path).ok()?;
    load_config_str(&raw)
}

pub(super) fn load_config_str(raw: &str) -> Option<ShredsUdpConfigFile> {
    serde_jsonc::from_str(raw)
        .or_else(|_| toml::from_str(raw))
        .ok()
}

pub(super) fn parse_watch_list(
    primary_var: &str,
    legacy_var: &str,
    defaults: &[&str],
) -> Vec<Pubkey> {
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

pub(super) fn apply_env_overrides(mut cfg: ShredsUdpConfig) -> ShredsUdpConfig {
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
