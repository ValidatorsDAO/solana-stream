use futures::StreamExt;
use napi::{
    bindgen_prelude::{spawn, Function, Unknown},
    threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode},
    tokio::{task::AbortHandle, time},
    Error, JsValue, Result, Status, ValueType,
};
use napi_derive::napi;
use serde::Serialize;
use solana_stream_sdk::{ShredstreamClient, SubscribeEntriesRequest};
use std::{sync::Once, time::Duration};

mod geyser;
mod quic;
mod request;
mod stream;
mod types;

pub use types::Bytes;
pub use types::StaticStr;

use stream::{describe, notify_status, resolve_idle_timeout, run_with_reconnect};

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
    /// Subscribe again when the stream ends or cannot be opened. Shreds are not replayed.
    /// Default: `false`.
    pub reconnect: Option<bool>,
    /// Close a stream that delivered nothing for this many milliseconds (`0` for never).
    /// Default: `30000` when this object or `onStatusCallback` is passed.
    pub idle_timeout_ms: Option<u32>,
}

/// Passed to `onStatusCallback` whenever the stream opens or stops.
#[napi(object)]
pub struct ShredsStreamStatus {
    /// `"connected"` or `"disconnected"`.
    #[napi(ts_type = "'connected' | 'disconnected'")]
    pub state: String,
    /// Why the stream stopped, when `state` is `"disconnected"`.
    pub reason: Option<String>,
    /// Milliseconds until the next attempt, when `reconnect` is `true`.
    pub retry_in_ms: Option<u32>,
}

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

    /// Like `subscribeEntries`, but each update is `{ slot, entries }` with the raw bytes.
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
        let request = request::parse(&request_json)?;

        let watched = options.is_some() || on_status_callback.is_some();
        let idle_timeout = resolve_idle_timeout(
            options.as_ref().and_then(|o| o.idle_timeout_ms),
            watched,
            IDLE_TIMEOUT,
        );
        let stream = Stream {
            endpoint: self.endpoint.clone(),
            request,
            on_receive_callback,
            on_status_callback,
            reconnect: options.and_then(|o| o.reconnect).unwrap_or(false),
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

impl Stream {
    async fn run(self) {
        run_with_reconnect(
            "Stream error",
            self.reconnect,
            self.on_status_callback.as_ref(),
            || self.stream_once(),
        )
        .await;
    }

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

        notify_status(
            self.on_status_callback.as_ref(),
            ShredsStreamStatus {
                state: "connected".to_string(),
                reason: None,
                retry_in_ms: None,
            },
        );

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
