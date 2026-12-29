//! NAPI-RS bindings for Shreds QUIC v1 (`erpc-shreds-quic-v1`).

use napi::{
    bindgen_prelude::{spawn, Function, Unknown},
    threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode},
    tokio::time,
    Error, Result,
};
use napi_derive::napi;
use solana_stream_sdk::{ShredsFilter, ShredsQuicClient};
use std::time::{Duration, Instant};

use crate::{
    check_function, describe, install_rustls_provider, request, Bytes, ShredsStream,
    ShredsStreamStatus, StatusCallback, IDLE_TIMEOUT, RETRY_MAX, RETRY_MIN,
};

#[napi(object)]
pub struct ShredsQuicStreamOptions {
    /// Optional authentication token sent on the `SQ01` control stream.
    pub token: Option<String>,
    /// Optional TLS SNI hostname override.
    pub server_name: Option<String>,
    /// Accept a self-signed TLS 1.3 Ed25519 certificate (for local test endpoints).
    pub allow_self_signed: Option<bool>,
    /// Optional 64-char hex Ed25519 public key pin when connecting to a self-signed server.
    pub pinned_ed25519_pubkey_hex: Option<String>,
    /// Handshake and control-ack timeout in milliseconds (default: `5000`).
    pub connect_timeout_ms: Option<u32>,
    /// Reconnect with exponential backoff (`200 ms` .. `10 s`) when disconnected. Default: `false`.
    pub reconnect: Option<bool>,
    /// Close a silent stream after this many milliseconds (`0` disables idle timeout). Default: `30000`.
    pub idle_timeout_ms: Option<u32>,
}

/// One filter-matched Solana transaction delivered over Shreds QUIC.
#[napi(object, object_from_js = false)]
pub struct ShredsQuicTxUpdate {
    pub slot: i64,
    pub entry_index: u32,
    pub tx_index: u32,
    #[napi(ts_type = "'legacy' | 'v0' | 'v1'")]
    pub format: String,
    pub is_vote: bool,
    #[napi(ts_type = "'datagram' | 'uniStream'")]
    pub delivery: String,
    #[napi(ts_type = "Uint8Array")]
    pub raw_tx: Bytes,
}

type QuicTxCallback = ThreadsafeFunction<ShredsQuicTxUpdate>;

fn decode_hex_32(hex_str: &str) -> Result<[u8; 32]> {
    let trimmed = hex_str.trim();
    if trimmed.len() != 64 {
        return Err(Error::from_reason(
            "pinnedEd25519PubkeyHex must be exactly 64 hex characters",
        ));
    }
    let mut out = [0u8; 32];
    for (idx, chunk) in trimmed.as_bytes().chunks_exact(2).enumerate() {
        let s = std::str::from_utf8(chunk)
            .map_err(|_| Error::from_reason("invalid UTF-8 in pinnedEd25519PubkeyHex"))?;
        out[idx] = u8::from_str_radix(s, 16)
            .map_err(|_| Error::from_reason("invalid hex digit in pinnedEd25519PubkeyHex"))?;
    }
    Ok(out)
}

#[napi]
pub struct ShredsQuicNativeClient {
    endpoint: String,
}

#[napi]
impl ShredsQuicNativeClient {
    #[napi(constructor)]
    pub fn new(endpoint: String) -> Self {
        Self { endpoint }
    }

    /// Subscribes to server-filtered Shreds QUIC transactions (`1 tx = 1 QUIC Datagram`,
    /// with oversized transactions arriving via dedicated unidirectional streams).
    ///
    /// Pass an empty string `""` as `request_json` to keep the server's default non-vote filter,
    /// or pass a JSON-serialized `ShredsRequest` for explicit server-side filtering.
    #[napi]
    pub fn subscribe_transactions_binary(
        &self,
        request_json: String,
        #[napi(ts_arg_type = "(err: Error | null, arg: ShredsQuicTxUpdate) => any")]
        on_receive_callback: Function<'_, ShredsQuicTxUpdate, Unknown<'static>>,
        #[napi(ts_arg_type = "((status: ShredsStreamStatus) => void) | undefined | null")]
        on_status_callback: Option<Function<'_, ShredsStreamStatus, Unknown<'static>>>,
        options: Option<ShredsQuicStreamOptions>,
    ) -> Result<ShredsStream> {
        check_function(&on_receive_callback, "onReceiveCallback")?;
        let on_receive_callback = on_receive_callback
            .build_threadsafe_function()
            .callee_handled::<true>()
            .build()?;
        let on_status_callback: Option<StatusCallback> = on_status_callback
            .map(|callback| {
                check_function(&callback, "onStatusCallback")?;
                callback.build_threadsafe_function().build()
            })
            .transpose()?;

        install_rustls_provider();
        let filter = if request_json.trim().is_empty() {
            ShredsFilter::new()
        } else {
            ShredsFilter::from_entries_request(request::parse(&request_json)?)
        };

        let pinned = options
            .as_ref()
            .and_then(|o| o.pinned_ed25519_pubkey_hex.as_deref())
            .map(decode_hex_32)
            .transpose()?;
        let allow_self_signed = options
            .as_ref()
            .and_then(|o| o.allow_self_signed)
            .unwrap_or(false)
            || pinned.is_some();
        let connect_timeout = Duration::from_millis(u64::from(
            options
                .as_ref()
                .and_then(|o| o.connect_timeout_ms)
                .unwrap_or(5_000)
                .max(100),
        ));
        let idle_timeout = match options.as_ref().and_then(|o| o.idle_timeout_ms) {
            Some(0) => Duration::MAX,
            Some(ms) => Duration::from_millis(u64::from(ms)),
            None => IDLE_TIMEOUT,
        };

        let runner = QuicStreamRunner {
            endpoint: self.endpoint.clone(),
            filter,
            token: options.as_ref().and_then(|o| o.token.clone()),
            server_name: options.as_ref().and_then(|o| o.server_name.clone()),
            allow_self_signed,
            pinned,
            connect_timeout,
            idle_timeout,
            reconnect: options.and_then(|o| o.reconnect).unwrap_or(false),
            on_receive_callback,
            on_status_callback,
        };
        let task = spawn(runner.run()).abort_handle();
        Ok(ShredsStream { task })
    }
}

struct QuicStreamRunner {
    endpoint: String,
    filter: ShredsFilter,
    token: Option<String>,
    server_name: Option<String>,
    allow_self_signed: bool,
    pinned: Option<[u8; 32]>,
    connect_timeout: Duration,
    idle_timeout: Duration,
    reconnect: bool,
    on_receive_callback: QuicTxCallback,
    on_status_callback: Option<StatusCallback>,
}

impl QuicStreamRunner {
    async fn run(self) {
        let mut delay = RETRY_MIN;
        loop {
            let started = Instant::now();
            let reason = match self.stream_once().await {
                Ok(()) => "the server ended the stream".to_string(),
                Err(reason) => reason,
            };
            if started.elapsed() > RETRY_MAX {
                delay = RETRY_MIN;
            }
            if self.on_status_callback.is_none() {
                eprintln!("Shreds QUIC stream error: {reason}");
            }
            self.notify(ShredsStreamStatus {
                state: "disconnected".to_string(),
                reason: Some(reason),
                retry_in_ms: self.reconnect.then_some(delay.as_millis() as u32),
            });
            if !self.reconnect {
                return;
            }
            time::sleep(delay).await;
            delay = (delay * 2).min(RETRY_MAX);
        }
    }

    fn notify(&self, status: ShredsStreamStatus) {
        if let Some(callback) = &self.on_status_callback {
            callback.call(status, ThreadsafeFunctionCallMode::NonBlocking);
        }
    }

    async fn stream_once(&self) -> std::result::Result<(), String> {
        let mut builder = ShredsQuicClient::endpoint(&self.endpoint)
            .filter(self.filter.clone())
            .connect_timeout(self.connect_timeout);
        if let Some(token) = &self.token {
            builder = builder.auth_token(token.clone());
        }
        if let Some(server_name) = &self.server_name {
            builder = builder.server_name(server_name.clone());
        }
        if self.allow_self_signed {
            builder = builder.accept_self_signed_ed25519(self.pinned);
        }
        let mut sub = builder
            .connect()
            .await
            .map_err(|e| format!("Connection error: {}", describe(&e)))?;

        self.notify(ShredsStreamStatus {
            state: "connected".to_string(),
            reason: None,
            retry_in_ms: None,
        });

        while let Some(tx) = time::timeout(self.idle_timeout, sub.next())
            .await
            .map_err(|_| format!("nothing received for {:?}", self.idle_timeout))?
            .map_err(|e| describe(&e))?
        {
            let update = ShredsQuicTxUpdate {
                slot: tx.slot as i64,
                entry_index: tx.entry_index,
                tx_index: u32::from(tx.tx_index),
                format: tx.format.as_str().to_owned(),
                is_vote: tx.is_vote,
                delivery: tx.delivery.as_str().to_owned(),
                raw_tx: Bytes(tx.raw_tx.to_vec()),
            };
            self.on_receive_callback
                .call(Ok(update), ThreadsafeFunctionCallMode::NonBlocking);
        }
        Ok(())
    }
}
