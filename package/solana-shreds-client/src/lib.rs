use futures::StreamExt;
use napi::{
    bindgen_prelude::{spawn, Function, Unknown},
    threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode},
    tokio::{task::AbortHandle, time},
    Error, JsValue, Result, Status, ValueType,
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
    /// match rarely; opening a stream then still ends after 30 s. Default: 30000.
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
    /// Closes the connection and stops reconnecting. Entries and statuses already on their
    /// way to the callbacks can still arrive.
    #[napi]
    pub fn close(&self) {
        self.task.abort();
    }
}

/// Called as `(error, json)`.
type EntriesCallback = ThreadsafeFunction<String>;
/// Called as `(status)`.
type StatusCallback =
    ThreadsafeFunction<ShredsStreamStatus, Unknown<'static>, ShredsStreamStatus, Status, false>;

/// Node.js aborts the process when a thread-safe function is made of anything but a function,
/// for example of the options in the wrong place.
fn check_function<T, R>(callback: &Function<'_, T, R>, name: &str) -> Result<()>
where
    T: napi::bindgen_prelude::JsValuesTupleIntoVec,
{
    match callback.to_unknown().get_type()? {
        ValueType::Function => Ok(()),
        _ => Err(Error::new(
            Status::FunctionExpected,
            format!("{name} must be a function"),
        )),
    }
}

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
        #[napi(ts_arg_type = "(err: Error | null, arg: string) => any")]
        on_receive_callback: Function<'_, String, Unknown<'static>>,
        #[napi(ts_arg_type = "((status: ShredsStreamStatus) => void) | undefined | null")]
        on_status_callback: Option<Function<'_, ShredsStreamStatus, Unknown<'static>>>,
        options: Option<ShredsStreamOptions>,
    ) -> Result<ShredsStream> {
        check_function(&on_receive_callback, "onReceiveCallback")?;
        let on_receive_callback: EntriesCallback = on_receive_callback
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

        // Without the new arguments, nothing ends a stream but the server.
        let watched = options.is_some() || on_status_callback.is_some();
        let idle_timeout = match options.as_ref().and_then(|o| o.idle_timeout_ms) {
            Some(0) => None,
            Some(ms) => Some(Duration::from_millis(ms.into())),
            None => watched.then_some(IDLE_TIMEOUT),
        };
        let stream = Stream {
            endpoint,
            request: sdk_request,
            on_receive_callback,
            on_status_callback,
            reconnect: options.and_then(|o| o.reconnect).unwrap_or(false),
            // Filters that match rarely say nothing about how long a server takes to answer.
            open_timeout: if watched {
                idle_timeout.unwrap_or(IDLE_TIMEOUT)
            } else {
                Duration::MAX
            },
            idle_timeout: idle_timeout.unwrap_or(Duration::MAX),
        };
        let task = spawn(stream.run()).abort_handle();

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
    on_receive_callback: EntriesCallback,
    on_status_callback: Option<StatusCallback>,
    reconnect: bool,
    open_timeout: Duration,
    idle_timeout: Duration,
}

/// The error with its causes: "transport error" alone does not say what went wrong.
fn describe(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        let cause_text = cause.to_string();
        if !text.ends_with(&cause_text) {
            text = format!("{text}: {cause_text}");
        }
        source = cause.source();
    }
    text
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
                .map_err(|e| format!("Connection error: {}", describe(&e)))?;
            client
                .subscribe_entries(self.request.clone())
                .await
                .map_err(|e| format!("Subscription error: {}", describe(&e)))
        };
        let mut stream = time::timeout(self.open_timeout, open)
            .await
            .map_err(|_| format!("no answer for {:?}", self.open_timeout))??;
        self.notify(ShredsStreamStatus {
            state: "connected".to_string(),
            reason: None,
            retry_in_ms: None,
        });

        while let Some(slot_entry) = time::timeout(self.idle_timeout, stream.next())
            .await
            .map_err(|_| format!("nothing received for {:?}", self.idle_timeout))?
        {
            let data = slot_entry.map_err(|e| describe(&e))?;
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
