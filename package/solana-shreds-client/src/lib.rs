use futures::StreamExt;
use napi::{
    threadsafe_function::{ErrorStrategy, ThreadsafeFunction, ThreadsafeFunctionCallMode},
    tokio::{task::AbortHandle, time},
    Error, Result,
};
use napi_derive::napi;
use serde::{Deserialize, Serialize};
use solana_stream_sdk::{
    CommitmentLevel as SDKCommitmentLevel, ShredstreamClient, SubscribeEntriesRequest,
    SubscribeRequestFilterAccounts, SubscribeRequestFilterSlots,
    SubscribeRequestFilterTransactions,
};
use std::{
    collections::HashMap,
    sync::Once,
    time::{Duration, Instant},
};

/// Shreds never pause for long, so a longer silence means that the connection is gone.
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// Delay before a new subscription. It doubles up to the maximum, and starts over once a
/// stream stayed open for longer than that.
const RETRY_MIN: Duration = Duration::from_millis(200);
const RETRY_MAX: Duration = Duration::from_secs(10);

fn install_rustls_provider() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        // Rustls 0.23 requires an explicit crypto provider; use ring-based default.
        rustls::crypto::ring::default_provider()
            .install_default()
            .expect("install rustls default crypto provider");
    });
}

#[napi]
#[derive(Deserialize)]
pub enum CommitmentLevel {
    Processed,
    Confirmed,
    Finalized,
}

impl From<CommitmentLevel> for SDKCommitmentLevel {
    fn from(level: CommitmentLevel) -> Self {
        match level {
            CommitmentLevel::Processed => SDKCommitmentLevel::Processed,
            CommitmentLevel::Confirmed => SDKCommitmentLevel::Confirmed,
            CommitmentLevel::Finalized => SDKCommitmentLevel::Finalized,
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SimpleFilterAccounts {
    #[serde(default)]
    pub account: Vec<String>,
    #[serde(default)]
    pub owner: Vec<String>,
    #[serde(default)]
    pub filters: Vec<String>,
    #[serde(default)]
    pub nonempty_txn_signature: Option<bool>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SimpleFilterTransactions {
    #[serde(default)]
    pub account_include: Vec<String>,
    #[serde(default)]
    pub account_exclude: Vec<String>,
    #[serde(default)]
    pub account_required: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SimpleFilterSlots {
    #[serde(default)]
    pub filter_by_commitment: Option<bool>,
    #[serde(default)]
    pub interslot_updates: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimpleEntriesRequest {
    #[serde(default)]
    pub accounts: Option<HashMap<String, SimpleFilterAccounts>>,
    #[serde(default)]
    pub transactions: Option<HashMap<String, SimpleFilterTransactions>>,
    #[serde(default)]
    pub slots: Option<HashMap<String, SimpleFilterSlots>>,
    pub commitment: Option<CommitmentLevel>,
}

#[napi(object)]
pub struct ShredsStreamOptions {
    /// Subscribe again when the stream ends or cannot be opened. Shreds are not replayed:
    /// what was sent in between is lost. Default: false.
    pub reconnect: Option<bool>,
    /// End a stream that delivers nothing for this long. 0 turns this off, for filters that
    /// match rarely. Default: 30000.
    pub idle_timeout_ms: Option<u32>,
}

#[napi(object)]
pub struct ShredsStreamStatus {
    #[napi(ts_type = "'connected' | 'disconnected'")]
    pub state: String,
    /// Why the stream ended or could not be opened. Set when `state` is `disconnected`.
    pub reason: Option<String>,
    /// When the next subscription starts. Unset when `state` is `connected`, and when there
    /// is no next one: the stream is over.
    pub retry_in_ms: Option<u32>,
}

/// An open subscription.
#[napi]
pub struct ShredsStream {
    task: AbortHandle,
}

#[napi]
impl ShredsStream {
    /// Closes the connection and stops reconnecting. Entries already on their way to the
    /// callback can still arrive.
    #[napi]
    pub fn close(&self) {
        self.task.abort();
    }
}

type StatusCallback = ThreadsafeFunction<ShredsStreamStatus, ErrorStrategy::Fatal>;

#[napi]
pub struct ShredsClient {
    endpoint: String,
}

#[napi]
impl ShredsClient {
    #[napi(constructor)]
    pub fn new(endpoint: String) -> Self {
        Self { endpoint }
    }

    /// Without `onStatusCallback` and `options`, a stream that ends or cannot be opened only
    /// writes a line to stderr, and nothing subscribes again. The two callbacks have a queue
    /// each: a status can arrive before or after the entries around it.
    #[napi]
    pub fn subscribe_entries(
        &self,
        request_json: String,
        on_receive_callback: ThreadsafeFunction<String>,
        #[napi(ts_arg_type = "((status: ShredsStreamStatus) => void) | undefined | null")]
        on_status_callback: Option<StatusCallback>,
        options: Option<ShredsStreamOptions>,
    ) -> Result<ShredsStream> {
        install_rustls_provider();
        let endpoint = self.endpoint.clone();

        let request: SimpleEntriesRequest = serde_json::from_str(&request_json)
            .map_err(|e| Error::from_reason(format!("JSON parse error: {}", e)))?;

        let sdk_request = SubscribeEntriesRequest {
            accounts: request
                .accounts
                .unwrap_or_default()
                .into_iter()
                .map(|(key, value)| {
                    (
                        key,
                        SubscribeRequestFilterAccounts {
                            account: value.account,
                            owner: value.owner,
                            filters: vec![],
                            nonempty_txn_signature: Some(
                                value.nonempty_txn_signature.unwrap_or_default(),
                            ),
                        },
                    )
                })
                .collect(),

            transactions: request
                .transactions
                .unwrap_or_default()
                .into_iter()
                .map(|(key, value)| {
                    (
                        key,
                        SubscribeRequestFilterTransactions {
                            account_include: value.account_include,
                            account_exclude: value.account_exclude,
                            account_required: value.account_required,
                        },
                    )
                })
                .collect(),

            slots: request
                .slots
                .unwrap_or_default()
                .into_iter()
                .map(|(key, value)| {
                    (
                        key,
                        SubscribeRequestFilterSlots {
                            filter_by_commitment: value.filter_by_commitment,
                            interslot_updates: value.interslot_updates,
                        },
                    )
                })
                .collect(),

            commitment: request
                .commitment
                .map(|c| SDKCommitmentLevel::from(c) as i32),
        };

        let idle_timeout = match &options {
            Some(options) => options
                .idle_timeout_ms
                .map_or(IDLE_TIMEOUT, |ms| Duration::from_millis(ms.into())),
            None if on_status_callback.is_some() => IDLE_TIMEOUT,
            None => Duration::ZERO,
        };
        let stream = Stream {
            endpoint,
            request: sdk_request,
            on_receive_callback,
            on_status_callback,
            reconnect: options.and_then(|o| o.reconnect).unwrap_or(false),
            // A timeout of 0 means none.
            idle_timeout: if idle_timeout.is_zero() {
                Duration::MAX
            } else {
                idle_timeout
            },
        };
        let task = napi::tokio::spawn(stream.run()).abort_handle();

        Ok(ShredsStream { task })
    }
}

// Keep the published JSON callback, including its field order. Serialize the
// borrowed wire bytes directly instead of constructing a Value for every byte.
#[derive(Serialize)]
struct EntriesUpdate<'a> {
    entries: &'a [u8],
    slot: u64,
}

struct Stream {
    endpoint: String,
    request: SubscribeEntriesRequest,
    on_receive_callback: ThreadsafeFunction<String>,
    on_status_callback: Option<StatusCallback>,
    reconnect: bool,
    idle_timeout: Duration,
}

impl Stream {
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
                eprintln!("Stream error: {reason}");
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

    /// Streams until the server ends the stream, or returns why it failed.
    async fn stream_once(&self) -> std::result::Result<(), String> {
        let open = async {
            let mut client = ShredstreamClient::connect(&self.endpoint)
                .await
                .map_err(|e| format!("Connection error: {e}"))?;
            client
                .subscribe_entries(self.request.clone())
                .await
                .map_err(|e| format!("Subscription error: {e}"))
        };
        let silent = |_| format!("nothing received for {:?}", self.idle_timeout);
        let mut stream = time::timeout(self.idle_timeout, open)
            .await
            .map_err(silent)??;
        self.notify(ShredsStreamStatus {
            state: "connected".to_string(),
            reason: None,
            retry_in_ms: None,
        });

        while let Some(slot_entry) = time::timeout(self.idle_timeout, stream.next())
            .await
            .map_err(silent)?
        {
            let data = slot_entry.map_err(|e| e.to_string())?;
            let json_data = serde_json::to_string(&EntriesUpdate {
                entries: &data.entries,
                slot: data.slot,
            })
            .map_err(|e| format!("Entry serialization failed: {e}"))?;

            self.on_receive_callback
                .call(Ok(json_data), ThreadsafeFunctionCallMode::NonBlocking);
        }
        Ok(())
    }
}
