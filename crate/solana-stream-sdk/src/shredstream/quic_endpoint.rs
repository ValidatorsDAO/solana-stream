//! Endpoint resolution and high-level [`ShredsQuicClient`] / [`ShredsQuicEndpointBuilder`]
//! entry points for Shreds QUIC v1 (`erpc-shreds-quic-v1`).

use std::{fmt, net::SocketAddr, time::Duration};

use tokio::net::lookup_host;

use super::{
    filter::ShredsFilter,
    quic::{ShredsQuicBuilder, ShredsQuicSubscription, DEFAULT_CONNECT_TIMEOUT},
    quic_wire::{ShredsQuicError, SHREDS_QUIC_DEFAULT_PORT},
};

/// Client entry point for subscribing to **ERPC Shreds QUIC** (`erpc-shreds-quic-v1`).
///
/// Accepts plain hostnames (`"shreds-ams6-1.erpc.global"`, defaulting to UDP port `443`),
/// `host:port` strings (`"shreds-ams6-1.erpc.global:443"`), URLs (`"quic://..."`), or
/// pre-resolved [`SocketAddr`] targets via [`ShredsQuicClient::builder`].
///
/// # Example
/// ```no_run
/// use solana_stream_sdk::{ShredsFilter, ShredsQuicClient};
///
/// #[tokio::main]
/// async fn main() -> Result<(), Box<dyn std::error::Error>> {
///     let filter = ShredsFilter::for_accounts(["6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P"]);
///     let mut sub = ShredsQuicClient::endpoint("shreds-ams6-1.erpc.global:443")
///         .filter(filter)
///         .connect()
///         .await?;
///
///     while let Some(tx) = sub.next().await? {
///         println!("slot={} sig={:?} len={}", tx.slot, tx.signature_bs58(), tx.raw_tx.len());
///     }
///     Ok(())
/// }
/// ```
pub struct ShredsQuicClient;

impl ShredsQuicClient {
    /// Connects immediately to `endpoint` (resolving DNS and defaulting UDP port to `443`)
    /// using the server's default filter settings.
    pub async fn connect(
        endpoint: impl AsRef<str>,
    ) -> Result<ShredsQuicSubscription, ShredsQuicError> {
        Self::endpoint(endpoint).connect().await
    }

    /// Connects to `endpoint` with the given [`ShredsFilter`] (or [`crate::SubscribeEntriesRequest`]).
    pub async fn connect_with_filter(
        endpoint: impl AsRef<str>,
        filter: impl Into<ShredsFilter>,
    ) -> Result<ShredsQuicSubscription, ShredsQuicError> {
        Self::endpoint(endpoint).filter(filter).connect().await
    }

    /// Starts configuring a Shreds QUIC subscription to a hostname, `host:port`, or URL.
    pub fn endpoint(endpoint: impl AsRef<str>) -> ShredsQuicEndpointBuilder {
        ShredsQuicEndpointBuilder {
            raw_endpoint: endpoint.as_ref().to_owned(),
            server_name_override: None,
            bind_addr: None,
            auth_token: None,
            filter: ShredsFilter::new(),
            self_signed_pin: None,
            allow_unpinned_self_signed: false,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
        }
    }

    /// Starts configuring a Shreds QUIC connection to a pre-resolved `SocketAddr` and TLS `server_name`.
    pub fn builder(endpoint: SocketAddr, server_name: impl Into<String>) -> ShredsQuicBuilder {
        ShredsQuicBuilder::new(endpoint, server_name.into())
    }
}

/// DNS-resolving builder created by [`ShredsQuicClient::endpoint`].
#[derive(Clone)]
#[must_use]
pub struct ShredsQuicEndpointBuilder {
    raw_endpoint: String,
    server_name_override: Option<String>,
    bind_addr: Option<SocketAddr>,
    auth_token: Option<String>,
    filter: ShredsFilter,
    self_signed_pin: Option<[u8; 32]>,
    allow_unpinned_self_signed: bool,
    connect_timeout: Duration,
}

impl fmt::Debug for ShredsQuicEndpointBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShredsQuicEndpointBuilder")
            .field("endpoint", &self.raw_endpoint)
            .field("server_name_override", &self.server_name_override)
            .field("bind_addr", &self.bind_addr)
            .field(
                "auth_token",
                &self.auth_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("filter", &self.filter)
            .field("connect_timeout", &self.connect_timeout)
            .finish()
    }
}

impl ShredsQuicEndpointBuilder {
    /// Overrides the TLS SNI hostname (defaults to the host parsed from `endpoint`).
    pub fn server_name(mut self, server_name: impl Into<String>) -> Self {
        self.server_name_override = Some(server_name.into());
        self
    }

    /// Overrides the local UDP bind address.
    pub const fn bind_addr(mut self, addr: SocketAddr) -> Self {
        self.bind_addr = Some(addr);
        self
    }

    /// Attaches an authentication token to the `SQ01` control stream.
    pub fn auth_token(mut self, token: impl Into<String>) -> Self {
        self.auth_token = Some(token.into());
        self
    }

    /// Sets the server-side [`ShredsFilter`] (or [`crate::SubscribeEntriesRequest`]).
    pub fn filter(mut self, filter: impl Into<ShredsFilter>) -> Self {
        self.filter = filter.into();
        self
    }

    /// Accepts a self-signed TLS 1.3 Ed25519 certificate, optionally pinned to `expected_pubkey`.
    pub const fn accept_self_signed_ed25519(mut self, expected_pubkey: Option<[u8; 32]>) -> Self {
        self.self_signed_pin = expected_pubkey;
        self.allow_unpinned_self_signed = expected_pubkey.is_none();
        self
    }

    /// Sets the handshake + control-ack timeout (default `5 s`).
    pub const fn connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self
    }

    /// Resolves `endpoint` and establishes the Shreds QUIC subscription.
    pub async fn connect(self) -> Result<ShredsQuicSubscription, ShredsQuicError> {
        let (host, port) = parse_quic_endpoint(&self.raw_endpoint)?;
        let server_name = self.server_name_override.unwrap_or_else(|| host.clone());
        let addr = resolve_quic_addr(&host, port, self.connect_timeout).await?;
        let mut builder = ShredsQuicClient::builder(addr, server_name)
            .filter(self.filter)
            .connect_timeout(self.connect_timeout);
        if let Some(bind) = self.bind_addr {
            builder = builder.bind_addr(bind);
        }
        if let Some(token) = self.auth_token {
            builder = builder.auth_token(token);
        }
        if self.self_signed_pin.is_some() || self.allow_unpinned_self_signed {
            builder = builder.accept_self_signed_ed25519(self.self_signed_pin);
        }
        builder.connect().await
    }
}

/// Parses `"host"`, `"host:port"`, `"[::1]:4433"`, or `"quic://host:port"` into `(host, port)`.
pub fn parse_quic_endpoint(raw: &str) -> Result<(String, u16), ShredsQuicError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ShredsQuicError::InvalidConfig(
            "Shreds QUIC endpoint must not be empty".to_owned(),
        ));
    }
    let without_scheme = if let Some((scheme, rest)) = trimmed.split_once("://") {
        match scheme.to_ascii_lowercase().as_str() {
            "quic" | "https" | "http" | "udp" => rest,
            other => {
                return Err(ShredsQuicError::InvalidConfig(format!(
                    "unsupported Shreds QUIC endpoint scheme '{other}://'"
                )));
            }
        }
    } else {
        trimmed
    };
    let authority = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim();
    if authority.is_empty() {
        return Err(ShredsQuicError::InvalidConfig(
            "Shreds QUIC endpoint is missing a hostname".to_owned(),
        ));
    }
    if let Ok(sock) = authority.parse::<SocketAddr>() {
        return Ok((sock.ip().to_string(), sock.port()));
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let Some((ipv6, tail)) = rest.split_once(']') else {
            return Err(ShredsQuicError::InvalidConfig(
                "unclosed IPv6 bracket in Shreds QUIC endpoint".to_owned(),
            ));
        };
        let port = if let Some(p) = tail.strip_prefix(':') {
            parse_nonzero_port(p)?
        } else if tail.is_empty() {
            SHREDS_QUIC_DEFAULT_PORT
        } else {
            return Err(ShredsQuicError::InvalidConfig(format!(
                "invalid port suffix '{tail}' in Shreds QUIC endpoint"
            )));
        };
        return Ok((ipv6.to_owned(), port));
    }
    if let Some((host, port_str)) = authority.rsplit_once(':') {
        if !host.is_empty() && !host.contains(':') {
            return Ok((host.to_owned(), parse_nonzero_port(port_str)?));
        }
    }
    Ok((authority.to_owned(), SHREDS_QUIC_DEFAULT_PORT))
}

fn parse_nonzero_port(port_str: &str) -> Result<u16, ShredsQuicError> {
    let port: u16 = port_str
        .parse()
        .map_err(|_| ShredsQuicError::InvalidConfig(format!("invalid UDP port '{port_str}'")))?;
    if port == 0 {
        return Err(ShredsQuicError::InvalidConfig(
            "UDP port must be non-zero".to_owned(),
        ));
    }
    Ok(port)
}

async fn resolve_quic_addr(
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<SocketAddr, ShredsQuicError> {
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return Ok(SocketAddr::new(ip, port));
    }
    let resolved = tokio::time::timeout(timeout, lookup_host((host, port)))
        .await
        .map_err(|_| ShredsQuicError::Transport(format!("DNS lookup timed out for {host}:{port}")))?
        .map_err(|e| {
            ShredsQuicError::Transport(format!("DNS lookup failed for {host}:{port}: {e}"))
        })?;
    let mut fallback = None;
    for addr in resolved {
        if addr.is_ipv4() {
            return Ok(addr);
        }
        if fallback.is_none() {
            fallback = Some(addr);
        }
    }
    fallback.ok_or_else(|| {
        ShredsQuicError::Transport(format!(
            "DNS lookup returned no addresses for {host}:{port}"
        ))
    })
}
