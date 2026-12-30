//! Low-level [`ShredsQuicBuilder`] and concurrent Datagram + Unidirectional-stream receiver
//! [`ShredsQuicSubscription`] for Shreds QUIC v1 (`0 ms` Head-of-Line blocking).

use std::{fmt, net::SocketAddr, time::Duration};

use bytes::Bytes;
use tokio::sync::mpsc;

use super::{
    filter::ShredsFilter,
    quic_wire::{
        decode_control_ack, decode_tx_frame_owned, encode_control_request, ShredsQuicDelivery,
        ShredsQuicError, ShredsQuicSubscribeAck, ShredsQuicTransaction,
    },
};

mod transport;

use transport::{build_quinn_client_config, spawn_uni_pump};

pub(crate) const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const UNI_STREAM_CHANNEL_CAP: usize = 1_024;

/// Low-level builder for a Shreds QUIC v1 subscription to a pre-resolved [`SocketAddr`].
#[derive(Clone)]
#[must_use]
pub struct ShredsQuicBuilder {
    endpoint: SocketAddr,
    server_name: String,
    bind_addr: Option<SocketAddr>,
    auth_token: Option<String>,
    filter: ShredsFilter,
    self_signed_pin: Option<[u8; 32]>,
    allow_unpinned_self_signed: bool,
    connect_timeout: Duration,
}

impl fmt::Debug for ShredsQuicBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShredsQuicBuilder")
            .field("endpoint", &self.endpoint)
            .field("server_name", &self.server_name)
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

impl ShredsQuicBuilder {
    pub(crate) fn new(endpoint: SocketAddr, server_name: String) -> Self {
        Self {
            endpoint,
            server_name,
            bind_addr: None,
            auth_token: None,
            filter: ShredsFilter::new(),
            self_signed_pin: None,
            allow_unpinned_self_signed: false,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
        }
    }

    /// Overrides the local UDP bind address.
    pub const fn bind_addr(mut self, addr: SocketAddr) -> Self {
        self.bind_addr = Some(addr);
        self
    }

    /// Attaches an authentication token to the initial control stream.
    pub fn auth_token(mut self, token: impl Into<String>) -> Self {
        self.auth_token = Some(token.into());
        self
    }

    /// Sets the server-side [`ShredsFilter`] (or [`crate::SubscribeEntriesRequest`]).
    pub fn filter(mut self, filter: impl Into<ShredsFilter>) -> Self {
        self.filter = filter.into();
        self
    }

    /// Accepts a self-signed TLS 1.3 Ed25519 server certificate, optionally pinned to `expected_pubkey`.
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

    /// Opens the QUIC connection, performs the `SQ01`/`SQA1` handshake, and returns a subscription.
    pub async fn connect(self) -> Result<ShredsQuicSubscription, ShredsQuicError> {
        let proto = self.filter.to_quic_proto_bytes();
        let control_req = encode_control_request(self.auth_token.as_deref(), proto.as_deref())?;
        let bind = self.bind_addr.unwrap_or_else(|| {
            if self.endpoint.is_ipv4() {
                SocketAddr::from(([0, 0, 0, 0], 0))
            } else {
                SocketAddr::from(([0u16; 8], 0))
            }
        });

        let mut quic_endpoint = quinn::Endpoint::client(bind)
            .map_err(|e| ShredsQuicError::Transport(format!("bind UDP socket {bind}: {e}")))?;
        quic_endpoint.set_default_client_config(build_quinn_client_config(
            self.self_signed_pin,
            self.allow_unpinned_self_signed,
        )?);

        let connecting = quic_endpoint
            .connect(self.endpoint, &self.server_name)
            .map_err(|e| ShredsQuicError::InvalidConfig(e.to_string()))?;

        let (connection, ack) = tokio::time::timeout(self.connect_timeout, async {
            let conn = connecting
                .await
                .map_err(|e| ShredsQuicError::Transport(format!("QUIC handshake failed: {e}")))?;
            let (mut send, mut recv) = conn
                .open_bi()
                .await
                .map_err(|e| ShredsQuicError::Transport(format!("open control stream: {e}")))?;
            send.write_all(&control_req)
                .await
                .map_err(|e| ShredsQuicError::Transport(format!("write control request: {e}")))?;
            send.finish()
                .map_err(|e| ShredsQuicError::Transport(format!("finish control request: {e}")))?;
            let ack_bytes = recv
                .read_to_end(4_096)
                .await
                .map_err(|e| ShredsQuicError::Transport(format!("read control ack: {e}")))?;
            Ok::<_, ShredsQuicError>((conn, decode_control_ack(&ack_bytes)?))
        })
        .await
        .map_err(|_| {
            ShredsQuicError::Transport(format!(
                "timed out connecting to {} after {:?}",
                self.endpoint, self.connect_timeout
            ))
        })??;

        let (uni_tx, uni_rx) = mpsc::channel(UNI_STREAM_CHANNEL_CAP);
        let uni_pump = spawn_uni_pump(connection.clone(), uni_tx);
        Ok(ShredsQuicSubscription {
            endpoint: quic_endpoint,
            connection,
            ack,
            uni_rx,
            uni_pump,
            dgram_eof: false,
            uni_eof: false,
        })
    }
}

/// Active Shreds QUIC subscription yielding filter-matched transactions with `0 ms` HOL blocking.
pub struct ShredsQuicSubscription {
    endpoint: quinn::Endpoint,
    connection: quinn::Connection,
    ack: ShredsQuicSubscribeAck,
    uni_rx: mpsc::Receiver<Bytes>,
    uni_pump: tokio::task::JoinHandle<()>,
    dgram_eof: bool,
    uni_eof: bool,
}

impl ShredsQuicSubscription {
    /// Server control acknowledgment negotiated during `connect()`.
    #[must_use]
    pub const fn ack(&self) -> &ShredsQuicSubscribeAck {
        &self.ack
    }

    /// Current smoothed RTT estimate from the QUIC transport.
    #[must_use]
    pub fn rtt(&self) -> Duration {
        self.connection.rtt()
    }

    /// Receives the next filter-matched Solana transaction from either a QUIC Datagram or a
    /// dedicated unidirectional fallback stream (`Ok(None)` when the server closes cleanly).
    pub async fn next(&mut self) -> Result<Option<ShredsQuicTransaction>, ShredsQuicError> {
        loop {
            if self.dgram_eof && self.uni_eof {
                return match self.connection.close_reason() {
                    None
                    | Some(
                        quinn::ConnectionError::ApplicationClosed(_)
                        | quinn::ConnectionError::LocallyClosed,
                    ) => Ok(None),
                    Some(err) => Err(ShredsQuicError::Transport(format!(
                        "QUIC connection lost: {err}"
                    ))),
                };
            }
            tokio::select! {
                dgram = self.connection.read_datagram(), if !self.dgram_eof => match dgram {
                    Ok(bytes) => {
                        return decode_tx_frame_owned(bytes, ShredsQuicDelivery::Datagram)
                            .map(Some);
                    }
                    Err(
                        quinn::ConnectionError::ApplicationClosed(_)
                        | quinn::ConnectionError::LocallyClosed,
                    ) => {
                        self.dgram_eof = true;
                    }
                    Err(err) => {
                        return Err(ShredsQuicError::Transport(format!("read_datagram: {err}")));
                    }
                },
                uni = self.uni_rx.recv(), if !self.uni_eof => match uni {
                    Some(bytes) => {
                        return decode_tx_frame_owned(bytes, ShredsQuicDelivery::UniStream)
                            .map(Some);
                    }
                    None => self.uni_eof = true,
                },
            }
        }
    }

    /// Gracefully closes the QUIC connection and waits for the local endpoint to drain.
    pub async fn close(self) {
        self.connection.close(0u32.into(), b"client closed");
        self.endpoint.wait_idle().await;
    }
}

impl Drop for ShredsQuicSubscription {
    fn drop(&mut self) {
        self.uni_pump.abort();
        self.connection.close(0u32.into(), b"subscription dropped");
    }
}
