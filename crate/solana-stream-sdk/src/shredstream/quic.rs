//! Low-level [`ShredsQuicBuilder`] and concurrent Datagram + Unidirectional-stream receiver
//! [`ShredsQuicSubscription`] for Shreds QUIC v1 (`0 ms` Head-of-Line blocking).

use std::{fmt, net::SocketAddr, sync::Arc, time::Duration};

use bytes::Bytes;
use tokio::{
    sync::{mpsc, Semaphore},
    task::JoinSet,
};

use super::{
    filter::ShredsFilter,
    quic_tls::{default_root_store, SelfSignedEd25519Verifier},
    quic_wire::{
        decode_control_ack, decode_tx_frame, encode_control_request, ShredsQuicDelivery,
        ShredsQuicError, ShredsQuicSubscribeAck, ShredsQuicTransaction, FRAME_HEADER_BYTES,
        MAX_TX_PAYLOAD_BYTES, SHREDS_QUIC_ALPN,
    },
};

pub(crate) const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(2);
const MAX_IDLE_TIMEOUT: Duration = Duration::from_secs(15);
const DATAGRAM_BUFFER_BYTES: usize = 16 << 20;
const INITIAL_MTU: u16 = 1_452;
const UNI_STREAM_CHANNEL_CAP: usize = 1_024;
const MAX_INFLIGHT_UNI_STREAMS: usize = 64;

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
            .field("auth_token", &self.auth_token.as_ref().map(|_| "[REDACTED]"))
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
        quic_endpoint.set_default_client_config(self.build_quinn_client_config()?);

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

    fn build_quinn_client_config(&self) -> Result<quinn::ClientConfig, ShredsQuicError> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let builder = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|e| ShredsQuicError::InvalidConfig(e.to_string()))?;
        let mut crypto = if self.self_signed_pin.is_some() || self.allow_unpinned_self_signed {
            builder
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(SelfSignedEd25519Verifier {
                    provider,
                    pinned: self.self_signed_pin,
                }))
                .with_no_client_auth()
        } else {
            builder
                .with_root_certificates(default_root_store())
                .with_no_client_auth()
        };
        crypto.alpn_protocols = vec![SHREDS_QUIC_ALPN.to_vec()];

        let quic_crypto = quinn::crypto::rustls::QuicClientConfig::try_from(crypto)
            .map_err(|e| ShredsQuicError::InvalidConfig(e.to_string()))?;
        let mut transport = quinn::TransportConfig::default();
        transport.keep_alive_interval(Some(KEEP_ALIVE_INTERVAL));
        transport.max_idle_timeout(Some(
            quinn::IdleTimeout::try_from(MAX_IDLE_TIMEOUT)
                .map_err(|e| ShredsQuicError::InvalidConfig(e.to_string()))?,
        ));
        transport.datagram_receive_buffer_size(Some(DATAGRAM_BUFFER_BYTES));
        transport.datagram_send_buffer_size(DATAGRAM_BUFFER_BYTES);
        transport.max_concurrent_uni_streams(1_024_u32.into());
        transport.initial_mtu(INITIAL_MTU);

        let mut cfg = quinn::ClientConfig::new(Arc::new(quic_crypto));
        cfg.transport_config(Arc::new(transport));
        Ok(cfg)
    }
}

fn spawn_uni_pump(
    uni_conn: quinn::Connection,
    uni_tx: mpsc::Sender<Bytes>,
) -> tokio::task::JoinHandle<()> {
    let uni_sem = Arc::new(Semaphore::new(MAX_INFLIGHT_UNI_STREAMS));
    tokio::spawn(async move {
        let mut readers = JoinSet::new();
        loop {
            tokio::select! {
                accepted = uni_conn.accept_uni() => match accepted {
                    Ok(mut recv) => {
                        let Ok(sem_permit) = Arc::clone(&uni_sem).acquire_owned().await else { break; };
                        let Ok(chan_permit) = uni_tx.clone().reserve_owned().await else { break; };
                        readers.spawn(async move {
                            let _sem = sem_permit;
                            if let Ok(buf) = recv.read_to_end(FRAME_HEADER_BYTES + MAX_TX_PAYLOAD_BYTES).await {
                                chan_permit.send(Bytes::from(buf));
                            }
                        });
                    }
                    Err(_) => break,
                },
                Some(_) = readers.join_next(), if !readers.is_empty() => {}
            }
        }
        while readers.join_next().await.is_some() {}
    })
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
                    Ok(bytes) => return decode_tx_frame(&bytes, ShredsQuicDelivery::Datagram).map(Some),
                    Err(quinn::ConnectionError::ApplicationClosed(_) | quinn::ConnectionError::LocallyClosed) => {
                        self.dgram_eof = true;
                    }
                    Err(err) => return Err(ShredsQuicError::Transport(format!("read_datagram: {err}"))),
                },
                uni = self.uni_rx.recv(), if !self.uni_eof => match uni {
                    Some(bytes) => return decode_tx_frame(&bytes, ShredsQuicDelivery::UniStream).map(Some),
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
