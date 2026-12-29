use futures::StreamExt;
use napi::{
    bindgen_prelude::{spawn, Function, ToNapiValue, TypeName, Uint8ArraySlice, Unknown},
    sys,
    threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode},
    tokio::{task::AbortHandle, time},
    Env, Error, JsValue, Result, Status, ValueType,
};
use napi_derive::napi;
use serde::Serialize;
use solana_stream_sdk::{ShredstreamClient, SubscribeEntriesRequest};
use std::{
    sync::Once,
    time::{Duration, Instant},
};

mod geyser;
mod quic;
mod request;

/// Shreds never pause for long, so a longer silence means that the connection is gone.
pub(crate) const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// Delay before a new subscription. It doubles up to the maximum, and starts over once a
/// stream stayed open for longer than that.
pub(crate) const RETRY_MIN: Duration = Duration::from_millis(200);
pub(crate) const RETRY_MAX: Duration = Duration::from_secs(10);

pub(crate) fn install_rustls_provider() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        // Rustls 0.23 requires an explicit crypto provider; use ring-based default.
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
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
    pub(crate) task: AbortHandle,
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

/// One message of the stream.
#[napi(object, object_from_js = false)]
pub struct ShredsUpdate {
    pub slot: i64,
    /// The serialized entries.
    #[napi(ts_type = "Uint8Array")]
    pub entries: Bytes,
}

/// Bytes that JavaScript gets as a `Uint8Array` in memory of its own. napi's `Uint8Array`
/// lends the memory of Rust instead. A worker thread that ends with messages in the queue
/// cannot take a loan any more, and napi 3.18 then never frees them.
#[derive(Default)]
pub struct Bytes(pub(crate) Vec<u8>);

impl TypeName for Bytes {
    fn type_name() -> &'static str {
        "Uint8Array"
    }

    fn value_type() -> ValueType {
        ValueType::Object
    }
}

impl ToNapiValue for Bytes {
    unsafe fn to_napi_value(env: sys::napi_env, bytes: Self) -> Result<sys::napi_value> {
        let array = Uint8ArraySlice::copy_from(&Env::from_raw(env), bytes.0)?;
        // SAFETY: the caller gives a valid `env`, and the array was made in it.
        unsafe { ToNapiValue::to_napi_value(env, array) }
    }
}

/// Called as `(error, json)` or `(error, update)`.
enum EntriesCallback {
    Json(ThreadsafeFunction<String>),
    Binary(ThreadsafeFunction<ShredsUpdate>),
}
/// Called as `(status)`.
pub(crate) type StatusCallback =
    ThreadsafeFunction<ShredsStreamStatus, Unknown<'static>, ShredsStreamStatus, Status, false>;

/// Node.js aborts the process when a thread-safe function is made of anything but a function,
/// for example of the options in the wrong place.
pub(crate) fn check_function<T, R>(callback: &Function<'_, T, R>, name: &str) -> Result<()>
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
        let on_receive_callback = on_receive_callback
            .build_threadsafe_function()
            .callee_handled::<true>()
            .build()?;
        self.subscribe(
            request_json,
            EntriesCallback::Json(on_receive_callback),
            on_status_callback,
            options,
        )
    }

    /// Like `subscribeEntries`, but the callback gets the bytes of the entries as they
    /// arrived, and not as the numbers of a JSON text.
    #[napi]
    pub fn subscribe_entries_binary(
        &self,
        request_json: String,
        #[napi(ts_arg_type = "(err: Error | null, arg: ShredsUpdate) => any")]
        on_receive_callback: Function<'_, ShredsUpdate, Unknown<'static>>,
        #[napi(ts_arg_type = "((status: ShredsStreamStatus) => void) | undefined | null")]
        on_status_callback: Option<Function<'_, ShredsStreamStatus, Unknown<'static>>>,
        options: Option<ShredsStreamOptions>,
    ) -> Result<ShredsStream> {
        check_function(&on_receive_callback, "onReceiveCallback")?;
        let on_receive_callback = on_receive_callback
            .build_threadsafe_function()
            .callee_handled::<true>()
            .build()?;
        self.subscribe(
            request_json,
            EntriesCallback::Binary(on_receive_callback),
            on_status_callback,
            options,
        )
    }

    fn subscribe(
        &self,
        request_json: String,
        on_receive_callback: EntriesCallback,
        on_status_callback: Option<Function<'_, ShredsStreamStatus, Unknown<'static>>>,
        options: Option<ShredsStreamOptions>,
    ) -> Result<ShredsStream> {
        let on_status_callback: Option<StatusCallback> = on_status_callback
            .map(|callback| {
                check_function(&callback, "onStatusCallback")?;
                callback.build_threadsafe_function().build()
            })
            .transpose()?;
        install_rustls_provider();
        let endpoint = self.endpoint.clone();

        let request = request::parse(&request_json)?;

        // Without the new arguments, nothing ends a stream but the server.
        let watched = options.is_some() || on_status_callback.is_some();
        let idle_timeout = match options.as_ref().and_then(|o| o.idle_timeout_ms) {
            Some(0) => None,
            Some(ms) => Some(Duration::from_millis(ms.into())),
            None => watched.then_some(IDLE_TIMEOUT),
        };
        let stream = Stream {
            endpoint,
            request,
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
pub(crate) fn describe(error: &dyn std::error::Error) -> String {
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
            let mode = ThreadsafeFunctionCallMode::NonBlocking;
            match &self.on_receive_callback {
                EntriesCallback::Binary(callback) => {
                    let update = ShredsUpdate {
                        slot: data.slot as i64,
                        entries: Bytes(data.entries),
                    };
                    callback.call(Ok(update), mode);
                }
                EntriesCallback::Json(callback) => {
                    let json = serde_json::to_string(&EntriesUpdate {
                        entries: &data.entries,
                        slot: data.slot,
                    })
                    .map_err(|e| format!("Entry serialization failed: {e}"))?;
                    callback.call(Ok(json), mode);
                }
            }
        }
        Ok(())
    }
}
