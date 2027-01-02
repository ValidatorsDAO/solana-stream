use anyhow::Context;
use std::env;
use std::path::Path;

use crate::utils::fallback::{DEFAULT_API_PORT, DEFAULT_CONFIG_PATH};

const DEFAULT_ERPC_BASE: &str = "https://edge.erpc.global";

#[derive(Clone)]
pub struct Settings {
    pub config_path: String,
    pub grpc_endpoint: String,
    pub x_token: Option<String>,
    pub rpc_endpoint: String,
    /// Separate RPC endpoint for sending transactions (optional).
    /// Falls back to `rpc_endpoint` when not set.
    pub send_rpc_endpoint: String,
    pub position_discovery_url: Option<String>,
    pub api_port: u16,
    /// Optional Discord webhook URL for notifications.
    pub webhook_url: Option<String>,
    /// Optional Bearer token for API authentication.
    pub api_token: Option<String>,
    /// When true, keep auto-trading new pools after each buy/sell cycle.
    /// When false (default), stop after one complete cycle.
    pub auto_loop: bool,
}

impl Settings {
    pub fn from_env() -> anyhow::Result<Self> {
        // Load .env.erpc if it exists (contains ERPC_API_KEY).
        let erpc_env_path = Path::new(".env.erpc");
        if erpc_env_path.exists() {
            dotenvy::from_path(erpc_env_path).ok();
        }

        let config_path =
            env::var("CONFIG_PATH").unwrap_or_else(|_| DEFAULT_CONFIG_PATH.to_string());
        let grpc_endpoint = env::var("GRPC_ENDPOINT").context("GRPC_ENDPOINT is missing")?;
        let x_token = env::var("X_TOKEN").ok();

        // Build RPC endpoint: prefer explicit SOLANA_RPC_ENDPOINT, then ERPC_API_KEY.
        let rpc_endpoint = if let Ok(explicit) = env::var("SOLANA_RPC_ENDPOINT") {
            explicit
        } else if let Ok(api_key) = env::var("ERPC_API_KEY") {
            format!("{}?api-key={}", DEFAULT_ERPC_BASE, api_key)
        } else {
            "https://api.mainnet-beta.solana.com".to_string()
        };

        let api_port = env::var("API_PORT")
            .ok()
            .and_then(|v| v.parse::<u16>().ok())
            .unwrap_or(DEFAULT_API_PORT);
        // Separate endpoint for sending transactions (optional).
        let send_rpc_endpoint = if let Ok(explicit) = env::var("SOLANA_SEND_RPC_ENDPOINT") {
            explicit
        } else if let Ok(api_key) = env::var("ERPC_SEND_API_KEY") {
            format!("{}?api-key={}", DEFAULT_ERPC_BASE, api_key)
        } else {
            rpc_endpoint.clone()
        };

        check_rpc_url("SOLANA_RPC_ENDPOINT", &rpc_endpoint)?;
        check_rpc_url("SOLANA_SEND_RPC_ENDPOINT", &send_rpc_endpoint)?;

        let webhook_url = env::var("WEBHOOK_URL").ok();
        let api_token = env::var("API_TOKEN").ok();
        let auto_loop = match parse_bool_env("AUTO_LOOP") {
            Some(v) => v,
            None => {
                if let Ok(raw) = env::var("AUTO_LOOP") {
                    log::warn!(
                        "AUTO_LOOP={:?} not recognized as bool — defaulting to false",
                        raw
                    );
                }
                false
            }
        };

        Ok(Self {
            config_path,
            grpc_endpoint,
            x_token,
            rpc_endpoint,
            send_rpc_endpoint,
            position_discovery_url: env::var_os("POSITION_DISCOVERY_URL")
                .map(|url| url.into_string().map_err(|_| anyhow::anyhow!("Invalid POSITION_DISCOVERY_URL")))
                .transpose()?,
            api_port,
            webhook_url,
            api_token,
            auto_loop,
        })
    }
}

/// Refuses a URL that no request can go to. The errors of the requests would show it as it is:
/// only `http` and `https` URLs lose their API key there.
fn check_rpc_url(name: &str, value: &str) -> anyhow::Result<()> {
    let usable = url::Url::parse(value).is_ok_and(|url| matches!(url.scheme(), "http" | "https"));
    anyhow::ensure!(usable, "{name} must be an http:// or https:// URL");
    Ok(())
}

fn parse_bool_env(key: &str) -> Option<bool> {
    let v = env::var(key).ok()?;
    match v.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" | "" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::check_rpc_url;

    #[test]
    fn an_rpc_url_is_http_and_a_refusal_does_not_show_it() {
        assert!(check_rpc_url("RPC", "https://edge.erpc.global?api-key=SECRET").is_ok());
        for value in ["wss://edge.erpc.global?api-key=SECRET", "edge.erpc.global/SECRET", ""] {
            let refusal = check_rpc_url("RPC", value).unwrap_err();
            assert_eq!(format!("{refusal:?}").lines().next(), Some("RPC must be an http:// or https:// URL"));
        }
    }
}
