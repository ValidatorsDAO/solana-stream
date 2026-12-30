//! Batched Geyser stream reader and background receiver task.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures::{stream::BoxStream, SinkExt, StreamExt};
use napi::{
    bindgen_prelude::{spawn, Buffer},
    tokio::{sync::Notify, task::AbortHandle},
    Error, Result, Status,
};
use napi_derive::napi;
use prost::Message;
use solana_stream_sdk::{
    yellowstone_grpc_client::{Disconnected, SubscribeDeshredRequestSink, SubscribeRequestSink},
    yellowstone_grpc_proto::{
        prelude::{SubscribeUpdate, SubscribeUpdateDeshred},
        tonic,
    },
};

use super::{decode, failed, request};
use crate::Bytes;

/// A batch takes no more updates from this size on. What the application keeps of an update can
/// keep the whole batch in memory.
const BATCH_BYTES: usize = 64 * 1024;

/// Where the requests of an open stream go.
#[derive(Clone)]
pub(super) enum Sink {
    Geyser(SubscribeRequestSink),
    Deshred(SubscribeDeshredRequestSink),
}

#[allow(
    clippy::large_enum_variant,
    reason = "it is encoded at once, and a box for each update costs more than the move"
)]
pub(super) enum Event {
    Update(SubscribeUpdate),
    Deshred(SubscribeUpdateDeshred),
    Disconnected(Disconnected),
}

pub(super) type Events = BoxStream<'static, std::result::Result<Event, tonic::Status>>;

#[napi(object, object_from_js = false)]
pub struct GeyserBank {
    pub slot: String,
    pub bank_id: String,
}

/// The connection dropped, and a new one is on its way. The numbers are uint64, as text.
#[napi(object, object_from_js = false)]
pub struct GeyserDisconnected {
    pub partial_banks: Vec<GeyserBank>,
    pub replay_from_slot: Option<String>,
}

/// What arrived since the last read.
#[napi(object, object_from_js = false)]
#[derive(Default)]
pub struct GeyserBatch {
    /// Encoded updates, each with its length in front (u32, little-endian).
    #[napi(ts_type = "Uint8Array")]
    pub updates: Bytes,
    /// Comes after `updates`.
    pub disconnected: Option<GeyserDisconnected>,
}

/// What the task that receives leaves for the next read.
#[derive(Default)]
struct Arrived {
    batch: GeyserBatch,
    end: Option<Result<()>>,
}

impl Arrived {
    fn is_full(&self) -> bool {
        self.batch.updates.0.len() >= BATCH_BYTES || self.batch.disconnected.is_some()
    }

    fn push(&mut self, event: Event) {
        match event {
            Event::Update(update) => self.push_update(&update),
            Event::Deshred(update) => self.push_update(&update),
            Event::Disconnected(event) => {
                let bank = |bank: &solana_stream_sdk::GeyserBankRef| GeyserBank {
                    slot: bank.slot.to_string(),
                    bank_id: bank.bank_id.to_string(),
                };
                self.batch.disconnected = Some(GeyserDisconnected {
                    partial_banks: event.partial_banks.iter().map(bank).collect(),
                    replay_from_slot: event.replay_from_slot.map(|slot| slot.to_string()),
                });
            }
        }
    }

    fn push_update(&mut self, update: &impl Message) {
        let bytes = &mut self.batch.updates.0;
        let length = update.encoded_len();
        bytes.reserve(4 + length);
        // tonic takes no message of 4 GiB, whatever the options say.
        bytes.extend_from_slice(&(length as u32).to_le_bytes());
        update.encode_raw(bytes);
    }
}

#[derive(Default)]
struct Shared {
    arrived: Mutex<Arrived>,
    /// There is something to read.
    filled: Notify,
    /// There is room again.
    emptied: Notify,
}

impl Shared {
    fn arrived(&self) -> MutexGuard<'_, Arrived> {
        self.arrived.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The task that receives. When it is over, however that came about, it tells the reader.
struct Receiver {
    shared: Arc<Shared>,
    end: Result<()>,
}

impl Receiver {
    async fn receive(mut self, mut events: Events, kind: &str) {
        self.end = loop {
            match events.next().await {
                Some(Ok(event)) => {
                    while self.shared.arrived().is_full() {
                        self.shared.emptied.notified().await;
                    }
                    let mut arrived = self.shared.arrived();
                    if arrived.end.is_some() {
                        return; // Closed.
                    }
                    arrived.push(event);
                    self.shared.filled.notify_one();
                }
                Some(Err(error)) => {
                    let reason = format!("{kind} stream receive failed");
                    break Err(failed(Status::GenericFailure, &reason, &error));
                }
                None => break Ok(()),
            }
        };
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        let end = std::mem::replace(&mut self.end, Ok(()));
        self.shared.arrived().end.get_or_insert(end);
        self.shared.filled.notify_one();
    }
}

/// An open subscription.
#[napi]
pub struct GeyserStream {
    /// Which stream it is, in the words of an error.
    kind: &'static str,
    shared: Arc<Shared>,
    sink: Mutex<Option<Sink>>,
    task: AbortHandle,
}

#[napi]
impl GeyserStream {
    pub(super) fn new(sink: Sink, events: Events, kind: &'static str) -> Self {
        let shared = Arc::<Shared>::default();
        let receiver = Receiver {
            shared: Arc::clone(&shared),
            end: Err(Error::from_reason(format!(
                "{kind} stream receive panicked"
            ))),
        };
        let task = spawn(receiver.receive(events, kind)).abort_handle();
        Self {
            kind,
            shared,
            sink: Mutex::new(Some(sink)),
            task,
        }
    }

    /// Resolves as soon as there is an update. Null means that the stream is over. Read again
    /// only after the last read is done.
    #[napi]
    pub async fn read(&self) -> Result<Option<GeyserBatch>> {
        loop {
            {
                let mut arrived = self.shared.arrived();
                let batch = std::mem::take(&mut arrived.batch);
                if !batch.updates.0.is_empty() || batch.disconnected.is_some() {
                    self.shared.emptied.notify_one();
                    return Ok(Some(batch));
                }
                if let Some(end) = arrived.end.take() {
                    arrived.end = Some(Ok(()));
                    return end.map(|()| None);
                }
            }
            self.shared.filled.notified().await;
        }
    }

    /// Sends another request on the open stream.
    #[napi]
    pub async fn write_raw(&self, request: Buffer) -> Result<()> {
        let sink = self
            .sink
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let sent = match sink {
            Some(Sink::Geyser(mut sink)) => {
                let request = request::decode(&request)?;
                sink.send(request).await.map_err(|error| error.into())
            }
            Some(Sink::Deshred(mut sink)) => {
                let request = decode(&request)?;
                sink.send(request).await.map_err(|error| error.into())
            }
            None => {
                let reason = "Cannot write to a closed subscription stream";
                return Err(Error::from_reason(reason));
            }
        };
        sent.map_err(|error: Box<dyn std::error::Error + Send + Sync>| {
            let reason = format!("{} stream send failed", self.kind);
            failed(Status::GenericFailure, &reason, error.as_ref())
        })
    }

    /// Ends the subscription. A read that waits gets null.
    #[napi]
    pub fn close(&self) {
        *self.shared.arrived() = Arrived {
            end: Some(Ok(())),
            ..Default::default()
        };
        self.shared.filled.notify_one();
        self.task.abort();
        self.sink
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }
}

impl Drop for GeyserStream {
    fn drop(&mut self) {
        self.task.abort();
    }
}
