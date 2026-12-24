//! The Geyser stream runner.
//!
//! It subscribes with `subscribe_with_reconnect` (yellowstone-grpc-client 17), the
//! recommended path: the stream reconnects by itself, replays from the last confirmed slot
//! and reports each dropped connection as `ReconnectEvent::Disconnected`, listing the banks
//! it delivered only in part. When the stream gives up (its retry budget is spent) or falls
//! silent, the runner subscribes again with `from_slot`. When the server no longer has that
//! slot, it continues from the oldest one the server has, or at the live tip, and tells the
//! receiver.
use anyhow::Context;
use futures::{SinkExt, StreamExt};
use log::{error, info, warn};
use solana_stream_sdk::yellowstone_grpc_proto::geyser::SubscribeRequestPing;
use solana_stream_sdk::{
    tune_geyser_grpc_builder, GeyserBackoff, GeyserBankRef, GeyserDisconnected, GeyserGrpcClient,
    GeyserGrpcClientError, GeyserReconnectConfig, GeyserReconnectEvent, GeyserReconnectPolicy,
    GeyserSubscribeRequest, GeyserSubscribeUpdate, GeyserUpdateOneof,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::{error::Elapsed, timeout, Instant};
use tonic::transport::ClientTlsConfig;
use tonic::{Code, Status};

/// Reconnects the stream makes by itself before it ends with the last error: after 100 ms,
/// 200 ms, … 3.2 s, about 6 s in all. A connection that delivers a block refills it.
pub const RECONNECT_BACKOFF: GeyserBackoff = GeyserBackoff::new(Duration::from_millis(100), 2.0, 6);

/// Delay before the runner subscribes again after the stream gave up; it doubles up to
/// [`RESUBSCRIBE_MAX_DELAY`] and starts over once a stream delivered updates.
const RESUBSCRIBE_DELAY: Duration = Duration::from_secs(1);
const RESUBSCRIBE_MAX_DELAY: Duration = Duration::from_secs(60);

/// Subscribe again when nothing arrived for this long. A connection can stop delivering
/// without an error (a NAT entry expired, a host went away). Yellowstone gRPC servers ping
/// every 10 s, so a longer silence means the connection is gone, however rarely the filters
/// match. Keep it well below the window a server replays (150 slots by default, about 60 s).
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// A server can count a connection that went silent until it notices, too.
const SILENT_CONNECTION_COUNTS: Duration = Duration::from_secs(120);

/// The oldest slots a server has are about to go: ask for the ones this far above them.
const OLDEST_SLOT_MARGIN: u64 = 10;

/// What the runner hands to the receiver.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub enum StreamEvent {
    Update(GeyserSubscribeUpdate),
    /// The connection dropped and the runner is reconnecting. Drop what you derived from
    /// `partial_banks`; the replay from `replay_from_slot` resends the ones at or above it
    /// whole.
    Disconnected(GeyserDisconnected),
    /// The server no longer has the slot to resume from, so updates may be missing and
    /// nothing resends them. The stream continues from `replay_from_slot`, or at the live tip
    /// without one. Load the current state (over RPC, for example), and keep what you load
    /// when a replayed update carries an older slot.
    UpdatesLost {
        replay_from_slot: Option<u64>,
    },
}

/// Streams events into `events_tx` until the server rejects the subscription in a way no
/// reconnect can fix (see [`status_of`]); the error carries the server's message.
///
/// Updates are dropped with a warning when `events_tx` is full. The other events are never
/// dropped.
pub async fn run_geyser_stream(
    grpc_endpoint: String,
    x_token: Option<String>,
    request: GeyserSubscribeRequest,
    tracked_slot: Arc<AtomicU64>,
    events_tx: mpsc::Sender<StreamEvent>,
) -> anyhow::Result<()> {
    run_with_backoff(
        grpc_endpoint,
        x_token,
        request,
        tracked_slot,
        events_tx,
        RECONNECT_BACKOFF,
        IDLE_TIMEOUT,
    )
    .await
}

async fn run_with_backoff(
    grpc_endpoint: String,
    x_token: Option<String>,
    mut request: GeyserSubscribeRequest,
    tracked_slot: Arc<AtomicU64>,
    events_tx: mpsc::Sender<StreamEvent>,
    reconnect_backoff: GeyserBackoff,
    idle_timeout: Duration,
) -> anyhow::Result<()> {
    let mut delay = RESUBSCRIBE_DELAY;
    let mut tried_oldest_slot = false;
    let mut silent_connection_until = Instant::now();
    // Banks that delivered content since the last `Disconnected` event.
    let mut banks = Vec::new();
    loop {
        let mut saw_updates = false;
        let error = match stream_once(
            &grpc_endpoint,
            x_token.as_deref(),
            &request,
            &tracked_slot,
            &events_tx,
            reconnect_backoff.clone(),
            idle_timeout,
            &mut banks,
            &mut saw_updates,
        )
        .await
        {
            Ok(()) => anyhow::anyhow!("the server ended the stream"),
            Err(error) => error,
        };

        if saw_updates {
            delay = RESUBSCRIBE_DELAY;
            tried_oldest_slot = false;
            silent_connection_until = Instant::now();
        }
        if error.is::<Elapsed>() {
            silent_connection_until = Instant::now() + SILENT_CONNECTION_COUNTS;
        }
        // Right after a silence, a limit on streams can still count the old connection.
        if let Some(status) = status_of(&error, Code::ResourceExhausted)
            .filter(|_| Instant::now() >= silent_connection_until)
        {
            return Err(anyhow::anyhow!(
                "the gRPC server ended the subscription with {:?}: {}. Not reconnecting: \
                 the server rejects the same request again. Send a smaller request \
                 (fewer filters, accounts or owners), or split it across connections.",
                status.code(),
                status.message()
            ));
        }
        if events_tx.is_closed() {
            return Err(anyhow::anyhow!("the update receiver was dropped"));
        }

        // Without a position to give up, OUT_OF_RANGE has another cause: retry as usual. The
        // client reports an update over its size limit with the same status.
        let had_position = resume_slot(&tracked_slot).is_some() || request.from_slot.is_some();
        let lost = status_of(&error, Code::OutOfRange)
            .filter(|s| had_position && !s.message().contains("message length too large"));
        if let Some(status) = lost {
            // The window moves on while the runner reconnects. When it outran this attempt as
            // well, do not chase it.
            let oldest = oldest_slot(status.message()).filter(|_| !tried_oldest_slot);
            tried_oldest_slot = oldest.is_some();
            let resume = oldest.map(|slot| slot + OLDEST_SLOT_MARGIN);
            tracked_slot.store(resume.map_or(0, |slot| slot + 1), Ordering::Relaxed);
            request.from_slot = None;
            delay = RESUBSCRIBE_DELAY;
            warn!(
                "The server no longer has the slot to resume from ({}). Continuing from slot \
                 {resume:?}: updates may be missing.",
                status.message()
            );
        } else {
            error!("Geyser stream failed: {error:#}");
        }
        let replay_from_slot = resume_slot(&tracked_slot);
        // The stream did not report this drop itself (it fell silent, or gave up).
        if !banks.is_empty() {
            let partial_banks = std::mem::take(&mut banks);
            send_event(
                &events_tx,
                StreamEvent::Disconnected(GeyserDisconnected {
                    partial_banks,
                    replay_from_slot,
                }),
            )
            .await?;
        }
        if lost.is_some() {
            send_event(&events_tx, StreamEvent::UpdatesLost { replay_from_slot }).await?;
        }

        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(RESUBSCRIBE_MAX_DELAY);
    }
}

/// Where a new subscription replays from: one slot before the last one seen.
fn resume_slot(tracked_slot: &AtomicU64) -> Option<u64> {
    tracked_slot.load(Ordering::Relaxed).checked_sub(1)
}

/// The oldest slot the server still has, as Yellowstone gRPC names it: "broadcast from 100 is
/// not available, last available: 250".
fn oldest_slot(message: &str) -> Option<u64> {
    let (_, slot) = message.split_once("last available: ")?;
    slot.trim().parse().ok()
}

#[allow(clippy::too_many_arguments)]
async fn stream_once(
    grpc_endpoint: &str,
    x_token: Option<&str>,
    request: &GeyserSubscribeRequest,
    tracked_slot: &AtomicU64,
    events_tx: &mpsc::Sender<StreamEvent>,
    reconnect_backoff: GeyserBackoff,
    idle_timeout: Duration,
    banks: &mut Vec<GeyserBankRef>,
    saw_updates: &mut bool,
) -> anyhow::Result<()> {
    let mut builder = tune_geyser_grpc_builder(GeyserGrpcClient::build_from_shared(
        grpc_endpoint.to_string(),
    )?)
    .set_reconnect_config(
        GeyserReconnectConfig::default()
            .with_backoff(reconnect_backoff)
            .with_policy(GeyserReconnectPolicy::Replay { slots_behind: 0 }),
    );
    if let Some(token) = x_token {
        builder = builder.x_token(Some(token.to_string()))?;
    }
    if grpc_endpoint.starts_with("https://") {
        builder = builder.tls_config(ClientTlsConfig::new().with_native_roots())?;
    }
    let mut client = timeout(idle_timeout, builder.connect())
        .await
        .context("connecting took too long")??;

    // The server replays only from the first request of a stream (Yellowstone gRPC 17), so
    // the resume point goes into this one. The stream keeps track of it from here on.
    let mut request = request.clone();
    if let Some(slot) = resume_slot(tracked_slot) {
        request.from_slot = Some(slot);
    }
    let (mut sink, mut stream) =
        timeout(idle_timeout, client.subscribe_with_reconnect(Some(request)))
            .await
            .context("subscribing took too long")??;

    while let Some(event) = timeout(idle_timeout, stream.next())
        .await
        .with_context(|| format!("nothing received for {idle_timeout:?}, not even a ping"))?
    {
        match event? {
            GeyserReconnectEvent::Update(update) => match &update.update_oneof {
                Some(GeyserUpdateOneof::Ping(_)) => {
                    let ping = GeyserSubscribeRequest {
                        ping: Some(SubscribeRequestPing { id: 1 }),
                        ..Default::default()
                    };
                    if let Err(err) = sink.send(ping).await {
                        warn!("Failed to respond to ping: {err:?}");
                    }
                }
                Some(GeyserUpdateOneof::Pong(_)) => {}
                _ => {
                    update_tracked_slot(&update, tracked_slot);
                    track_bank(&update, resume_slot(tracked_slot), banks);
                    *saw_updates = true;
                    if let Err(err) = events_tx.try_send(StreamEvent::Update(update)) {
                        match err {
                            mpsc::error::TrySendError::Full(_) => {
                                warn!("Dropping update: the update channel is full")
                            }
                            mpsc::error::TrySendError::Closed(_) => {
                                anyhow::bail!("the update receiver was dropped")
                            }
                        }
                    }
                }
            },
            GeyserReconnectEvent::Disconnected(disconnected) => {
                info!(
                    "Geyser connection dropped; reconnecting from slot {:?}, {} partial bank(s) to discard",
                    disconnected.replay_from_slot,
                    disconnected.partial_banks.len()
                );
                // The stream follows the confirmed slot even while the filters match nothing,
                // and every bank it lists as partial is at or above it. A new subscription
                // resumes one slot below `tracked_slot`.
                if let Some(slot) = disconnected.replay_from_slot {
                    tracked_slot.store(slot.saturating_add(1), Ordering::Relaxed);
                }
                banks.clear();
                send_event(events_tx, StreamEvent::Disconnected(disconnected)).await?;
            }
        }
    }
    Ok(())
}

/// Waits for room when `events_tx` is full, so the event is never dropped.
async fn send_event(
    events_tx: &mpsc::Sender<StreamEvent>,
    event: StreamEvent,
) -> anyhow::Result<()> {
    events_tx
        .send(event)
        .await
        .map_err(|_| anyhow::anyhow!("the update receiver was dropped"))
}

/// The server's status in `error`, if it has this code. Two codes need more than a retry.
///
/// `RESOURCE_EXHAUSTED` ends [`run_geyser_stream`]. Yellowstone gRPC 17 ends a `Subscribe`
/// stream whose request is larger than the server's `max_decoding_message_size` with it, and
/// a message that names the limit. The reconnecting stream retries it within its budget (it
/// also treats the status as transient) and then ends with it; subscribing again would get
/// the same answer.
///
/// `OUT_OF_RANGE` answers a `from_slot` older than the slots the server keeps. Asking for it
/// again would get the same answer from then on, so the runner gives the position up.
fn status_of(error: &anyhow::Error, code: Code) -> Option<&Status> {
    error
        .chain()
        .find_map(|cause| {
            cause.downcast_ref::<Status>().or_else(|| {
                match cause.downcast_ref::<GeyserGrpcClientError>() {
                    Some(GeyserGrpcClientError::TonicStatus(status)) => Some(status),
                    _ => None,
                }
            })
        })
        .filter(|status| status.code() == code)
}

fn update_tracked_slot(update: &GeyserSubscribeUpdate, tracked_slot: &AtomicU64) {
    let maybe_slot = match &update.update_oneof {
        Some(GeyserUpdateOneof::Transaction(tx)) => Some(tx.slot),
        Some(GeyserUpdateOneof::Slot(slot)) => Some(slot.slot),
        Some(GeyserUpdateOneof::Block(block)) => Some(block.slot),
        Some(GeyserUpdateOneof::BlockMeta(block_meta)) => Some(block_meta.slot),
        Some(GeyserUpdateOneof::Account(account)) => Some(account.slot),
        Some(GeyserUpdateOneof::Entry(entry)) => Some(entry.slot),
        _ => None,
    };

    if let Some(slot) = maybe_slot {
        tracked_slot.fetch_max(slot, Ordering::Relaxed);
    }
}

/// Adds the bank that the update belongs to, and drops the ones before the slot to resume
/// from.
fn track_bank(
    update: &GeyserSubscribeUpdate,
    resume_slot: Option<u64>,
    banks: &mut Vec<GeyserBankRef>,
) {
    let (slot, bank_id) = match &update.update_oneof {
        Some(GeyserUpdateOneof::Transaction(tx)) => (tx.slot, Some(tx.bank_id)),
        Some(GeyserUpdateOneof::Account(account)) => (account.slot, account.bank_id),
        Some(GeyserUpdateOneof::TransactionStatus(tx)) => (tx.slot, Some(tx.bank_id)),
        Some(GeyserUpdateOneof::Entry(entry)) => (entry.slot, Some(entry.bank_id)),
        _ => return,
    };
    let Some(bank_id) = bank_id else { return };
    let bank = GeyserBankRef { slot, bank_id };
    if !banks.contains(&bank) {
        banks.retain(|bank| resume_slot.is_none_or(|resume| bank.slot >= resume));
        banks.push(bank);
    }
}

#[cfg(test)]
mod tests {
    use super::{run_with_backoff, StreamEvent};
    use futures::stream::{self, BoxStream};
    use futures::StreamExt;
    use solana_stream_sdk::yellowstone_grpc_proto::geyser::geyser_server::{Geyser, GeyserServer};
    use solana_stream_sdk::yellowstone_grpc_proto::geyser::subscribe_update::UpdateOneof;
    use solana_stream_sdk::yellowstone_grpc_proto::geyser::{
        GetBlockHeightRequest, GetBlockHeightResponse, GetLatestBlockhashRequest,
        GetLatestBlockhashResponse, GetSlotRequest, GetSlotResponse, GetVersionRequest,
        GetVersionResponse, IsBlockhashValidRequest, IsBlockhashValidResponse, PingRequest,
        PongResponse, SubscribeDeshredRequest, SubscribeGossipRequest, SubscribeReplayInfoRequest,
        SubscribeReplayInfoResponse, SubscribeRequest, SubscribeUpdate, SubscribeUpdateDeshred,
        SubscribeUpdateGossip,
    };
    use solana_stream_sdk::yellowstone_grpc_proto::geyser::{
        SlotStatus, SubscribeUpdateAccount, SubscribeUpdateAccountInfo, SubscribeUpdatePing,
        SubscribeUpdateSlot,
    };
    use solana_stream_sdk::{GeyserBackoff, GeyserBankRef, GEYSER_RECONNECT_FILTER_KEY};
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tokio::sync::mpsc;
    use tonic::transport::server::TcpIncoming;
    use tonic::transport::Server;
    use tonic::{Request, Response, Status, Streaming};

    /// The message yellowstone-grpc-geyser 17 sends with the status, in its shape.
    const SERVER_MESSAGE: &str =
        "request too large: 70000 bytes exceeds max_decoding_message_size of 65536 bytes";

    type UpdateStream = BoxStream<'static, Result<SubscribeUpdate, Status>>;
    type Script = Arc<dyn Fn(usize, Streaming<SubscribeRequest>) -> UpdateStream + Send + Sync>;

    /// A Geyser server whose `Subscribe` streams come from `script`, called with the
    /// 0-based number of the call and the client's request stream.
    struct MockGeyser {
        subscribe_calls: Arc<AtomicUsize>,
        script: Script,
    }

    /// Ends a `Subscribe` stream with RESOURCE_EXHAUSTED when the first request that asks
    /// for something arrives, as a 17.0.0 server does for a request over its
    /// `max_decoding_message_size`. The empty request `subscribe()` sends first passes.
    fn reject_with_resource_exhausted(
        _call: usize,
        requests: Streaming<SubscribeRequest>,
    ) -> UpdateStream {
        Box::pin(stream::once(async move {
            let mut requests = requests;
            while let Some(Ok(request)) = requests.next().await {
                if request != SubscribeRequest::default() {
                    break;
                }
            }
            Err(Status::resource_exhausted(SERVER_MESSAGE))
        }))
    }

    async fn serve(script: Script) -> (String, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
        let subscribe_calls = Arc::new(AtomicUsize::new(0));
        let incoming = TcpIncoming::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = incoming.local_addr().unwrap();
        let geyser = MockGeyser {
            subscribe_calls: subscribe_calls.clone(),
            script,
        };
        let server = tokio::spawn(async move {
            let _ = Server::builder()
                .add_service(GeyserServer::new(geyser))
                .serve_with_incoming(incoming)
                .await;
        });
        (format!("http://{addr}"), subscribe_calls, server)
    }

    fn unimplemented<T>() -> Result<Response<T>, Status> {
        Err(Status::unimplemented("not used by this test"))
    }

    #[tonic::async_trait]
    impl Geyser for MockGeyser {
        type SubscribeStream = BoxStream<'static, Result<SubscribeUpdate, Status>>;
        type SubscribeDeshredStream = BoxStream<'static, Result<SubscribeUpdateDeshred, Status>>;
        type SubscribeGossipStream = BoxStream<'static, Result<SubscribeUpdateGossip, Status>>;

        async fn subscribe(
            &self,
            request: Request<Streaming<SubscribeRequest>>,
        ) -> Result<Response<Self::SubscribeStream>, Status> {
            let call = self.subscribe_calls.fetch_add(1, Ordering::SeqCst);
            Ok(Response::new((self.script)(call, request.into_inner())))
        }

        async fn subscribe_deshred(
            &self,
            _request: Request<Streaming<SubscribeDeshredRequest>>,
        ) -> Result<Response<Self::SubscribeDeshredStream>, Status> {
            unimplemented()
        }

        async fn subscribe_gossip(
            &self,
            _request: Request<SubscribeGossipRequest>,
        ) -> Result<Response<Self::SubscribeGossipStream>, Status> {
            unimplemented()
        }

        async fn subscribe_replay_info(
            &self,
            _request: Request<SubscribeReplayInfoRequest>,
        ) -> Result<Response<SubscribeReplayInfoResponse>, Status> {
            unimplemented()
        }

        async fn ping(
            &self,
            _request: Request<PingRequest>,
        ) -> Result<Response<PongResponse>, Status> {
            unimplemented()
        }

        async fn get_latest_blockhash(
            &self,
            _request: Request<GetLatestBlockhashRequest>,
        ) -> Result<Response<GetLatestBlockhashResponse>, Status> {
            unimplemented()
        }

        async fn get_block_height(
            &self,
            _request: Request<GetBlockHeightRequest>,
        ) -> Result<Response<GetBlockHeightResponse>, Status> {
            unimplemented()
        }

        async fn get_slot(
            &self,
            _request: Request<GetSlotRequest>,
        ) -> Result<Response<GetSlotResponse>, Status> {
            unimplemented()
        }

        async fn is_blockhash_valid(
            &self,
            _request: Request<IsBlockhashValidRequest>,
        ) -> Result<Response<IsBlockhashValidResponse>, Status> {
            unimplemented()
        }

        async fn get_version(
            &self,
            _request: Request<GetVersionRequest>,
        ) -> Result<Response<GetVersionResponse>, Status> {
            unimplemented()
        }
    }

    /// `{:?}` of whatever the runner returns, so this test reads the same before and
    /// after the runner learned to return an error.
    fn describe<T: std::fmt::Debug>(value: T) -> String {
        format!("{value:?}")
    }

    #[tokio::test]
    async fn resource_exhausted_stops_the_runner_with_the_server_message() {
        let (endpoint, subscribe_calls, server) =
            serve(Arc::new(reject_with_resource_exhausted)).await;

        // The stream reconnects twice by itself before it ends with the status.
        const RETRIES: u32 = 2;
        let (events_tx, _events_rx) = mpsc::channel(8);
        let request = SubscribeRequest {
            slots: [("slots".to_string(), Default::default())].into(),
            ..Default::default()
        };
        let runner = tokio::spawn(run_with_backoff(
            endpoint,
            None,
            request,
            Arc::new(AtomicU64::new(0)),
            events_tx,
            GeyserBackoff::new(Duration::from_millis(1), 1.0, RETRIES),
            super::IDLE_TIMEOUT,
        ));

        // A runner that subscribes again does so 1 s after the stream gave up.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while !runner.is_finished() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let finished = runner.is_finished();
        let calls = subscribe_calls.load(Ordering::SeqCst);
        if !finished {
            runner.abort();
        }
        server.abort();

        assert!(
            finished,
            "the runner kept reconnecting after RESOURCE_EXHAUSTED ({calls} subscribe calls in 3 s)"
        );
        assert_eq!(
            calls,
            1 + RETRIES as usize,
            "the runner subscribed again after the stream gave up on RESOURCE_EXHAUSTED"
        );
        let outcome = describe(runner.await.unwrap());
        assert!(
            outcome.contains(SERVER_MESSAGE) && outcome.contains("ResourceExhausted"),
            "the runner did not report the server's status and message: {outcome}"
        );
    }

    fn update(filter: &str, update: UpdateOneof) -> Result<SubscribeUpdate, Status> {
        Ok(SubscribeUpdate {
            filters: vec![filter.to_string()],
            update_oneof: Some(update),
            created_at: None,
        })
    }

    fn account(slot: u64) -> Result<SubscribeUpdate, Status> {
        update(
            "accounts",
            UpdateOneof::Account(SubscribeUpdateAccount {
                account: Some(SubscribeUpdateAccountInfo::default()),
                slot,
                is_startup: false,
                bank_id: Some(7),
            }),
        )
    }

    fn dropped() -> Result<SubscribeUpdate, Status> {
        Err(Status::unavailable("connection reset"))
    }

    /// Runs the runner against a server that answers its n-th subscription with `answer(n)`,
    /// until it subscribed `calls` times. Returns the `from_slot` of each subscription, and
    /// the events as text.
    async fn run_until(
        calls: usize,
        stream_retries: u32,
        idle_timeout: Duration,
        first_from_slot: Option<u64>,
        answer: fn(usize) -> UpdateStream,
    ) -> (Vec<Option<u64>>, Vec<String>) {
        let from_slots = Arc::new(Mutex::new(Vec::new()));
        let recorded = from_slots.clone();
        let (endpoint, _calls, server) = serve(Arc::new(move |call, mut requests| {
            let recorded = recorded.clone();
            Box::pin(
                stream::once(async move {
                    if let Some(Ok(request)) = requests.next().await {
                        recorded.lock().unwrap().push(request.from_slot);
                    }
                    // The answer keeps the request stream open, as a server does.
                    answer(call).map(move |item| {
                        let _open = &requests;
                        item
                    })
                })
                .flatten(),
            )
        }))
        .await;
        let (events_tx, mut events_rx) = mpsc::channel(64);
        let runner = tokio::spawn(run_with_backoff(
            endpoint,
            None,
            SubscribeRequest {
                accounts: [("accounts".to_string(), Default::default())].into(),
                from_slot: first_from_slot,
                ..Default::default()
            },
            Arc::new(AtomicU64::new(0)),
            events_tx,
            GeyserBackoff::new(Duration::from_millis(1), 1.0, stream_retries),
            idle_timeout,
        ));
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while from_slots.lock().unwrap().len() < calls && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        runner.abort();
        server.abort();

        let mut events = Vec::new();
        while let Ok(event) = events_rx.try_recv() {
            events.push(match event {
                StreamEvent::Update(update) => match update.update_oneof {
                    Some(UpdateOneof::Account(account)) => format!("update {}", account.slot),
                    other => format!("{other:?}"),
                },
                StreamEvent::Disconnected(event) => format!(
                    "disconnected {:?} {:?}",
                    event
                        .partial_banks
                        .iter()
                        .map(|bank| (bank.slot, bank.bank_id))
                        .collect::<Vec<_>>(),
                    event.replay_from_slot
                ),
                StreamEvent::UpdatesLost { replay_from_slot } => {
                    format!("lost {replay_from_slot:?}")
                }
            });
        }
        let from_slots = from_slots.lock().unwrap().clone();
        (from_slots, events)
    }

    fn refuse(slot: u64, oldest: u64) -> UpdateStream {
        Box::pin(stream::iter([Err(Status::out_of_range(format!(
            "broadcast from {slot} is not available, last available: {oldest}"
        )))]))
    }

    #[tokio::test]
    async fn a_lost_position_moves_to_the_oldest_slot_then_to_the_tip_and_the_receiver_is_told() {
        // The request's own from_slot is for the first subscription only.
        let (from_slots, events) =
            run_until(4, 0, super::IDLE_TIMEOUT, Some(100), |call| match call {
                0 => Box::pin(stream::iter([account(500), dropped()])),
                1 => refuse(499, 700),
                2 => refuse(710, 720),
                _ => Box::pin(stream::iter([account(900)]).chain(stream::pending())),
            })
            .await;
        assert_eq!(from_slots, [Some(100), Some(499), Some(710), None]);
        assert_eq!(
            events,
            [
                "update 500",
                "disconnected [(500, 7)] Some(499)",
                "lost Some(710)",
                "lost None",
                "update 900"
            ]
        );
    }

    #[tokio::test]
    async fn an_update_over_the_size_limit_does_not_give_up_the_position() {
        let (from_slots, _) = run_until(2, 0, super::IDLE_TIMEOUT, None, |call| match call {
            0 => Box::pin(stream::iter([
                account(500),
                Err(Status::out_of_range(
                    "Error, decoded message length too large: found 5 bytes, the limit is: 4 bytes",
                )),
            ])),
            _ => Box::pin(stream::pending()),
        })
        .await;
        assert_eq!(from_slots, [None, Some(499)]);
    }

    #[tokio::test]
    async fn a_stream_that_falls_silent_is_replaced_and_pings_alone_keep_it() {
        let started = tokio::time::Instant::now();
        let (from_slots, events) =
            run_until(3, 0, Duration::from_millis(400), None, |call| match call {
                0 => {
                    let pings = stream::iter(0..5).then(|_| async {
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        update("", UpdateOneof::Ping(SubscribeUpdatePing {}))
                    });
                    Box::pin(
                        stream::iter([account(500)])
                            .chain(pings)
                            .chain(stream::pending()),
                    )
                }
                // The server still counts the silent connection against a limit.
                1 => Box::pin(stream::iter([Err(Status::resource_exhausted(
                    "too many streams",
                ))])),
                _ => Box::pin(stream::iter([account(500)]).chain(stream::pending())),
            })
            .await;
        assert_eq!(from_slots, [None, Some(499), Some(499)]);
        assert_eq!(
            events,
            [
                "update 500",
                "disconnected [(500, 7)] Some(499)",
                "update 500"
            ]
        );
        // 750 ms of pings, 400 ms of silence, then the runner's delays of 1 s and 2 s.
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_millis(4100),
            "replaced after {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn a_new_subscription_replays_from_the_slot_the_stream_named() {
        // Filters that match rarely: the last update is long gone, the chain is at 5000.
        let (from_slots, _) = run_until(3, 1, super::IDLE_TIMEOUT, None, |call| match call {
            0 => Box::pin(stream::iter([
                account(10),
                update(
                    GEYSER_RECONNECT_FILTER_KEY,
                    UpdateOneof::Slot(SubscribeUpdateSlot {
                        slot: 5000,
                        status: SlotStatus::SlotConfirmed as i32,
                        ..Default::default()
                    }),
                ),
                dropped(),
            ])),
            1 => Box::pin(stream::iter([dropped()])),
            _ => Box::pin(stream::pending()),
        })
        .await;
        assert_eq!(from_slots, [None, Some(5000), Some(5000)]);
    }

    /// The first connection delivers one account write of bank (slot 42, bank id 7) and
    /// drops before the bank's block meta; later connections stay open and send nothing.
    fn drop_mid_bank(call: usize, _requests: Streaming<SubscribeRequest>) -> UpdateStream {
        if call > 0 {
            return Box::pin(stream::pending());
        }
        let account = SubscribeUpdate {
            filters: vec!["accounts".to_string()],
            update_oneof: Some(UpdateOneof::Account(SubscribeUpdateAccount {
                account: Some(SubscribeUpdateAccountInfo::default()),
                slot: 42,
                is_startup: false,
                bank_id: Some(7),
            })),
            created_at: None,
        };
        Box::pin(stream::iter(vec![
            Ok(account),
            Err(Status::unavailable("connection reset")),
        ]))
    }

    #[tokio::test]
    async fn a_connection_dropped_mid_bank_reaches_the_receiver_as_disconnected() {
        let (endpoint, _subscribe_calls, server) = serve(Arc::new(drop_mid_bank)).await;
        let request = SubscribeRequest {
            accounts: [("accounts".to_string(), Default::default())].into(),
            ..Default::default()
        };
        let (events_tx, mut events_rx) = mpsc::channel(8);
        let runner = tokio::spawn(run_with_backoff(
            endpoint,
            None,
            request,
            Arc::new(AtomicU64::new(0)),
            events_tx,
            GeyserBackoff::new(Duration::from_millis(1), 1.0, 2),
            super::IDLE_TIMEOUT,
        ));

        let mut events = Vec::new();
        while events.len() < 2 {
            match tokio::time::timeout(Duration::from_secs(3), events_rx.recv()).await {
                Ok(Some(event)) => events.push(event),
                _ => break,
            }
        }
        runner.abort();
        server.abort();

        assert!(
            matches!(
                events.first(),
                Some(StreamEvent::Update(update))
                    if matches!(update.update_oneof, Some(UpdateOneof::Account(_)))
            ),
            "expected the account write first, got {events:?}"
        );
        match events.get(1) {
            Some(StreamEvent::Disconnected(disconnected)) => assert_eq!(
                disconnected.partial_banks,
                vec![GeyserBankRef {
                    slot: 42,
                    bank_id: 7
                }],
                "the bank delivered in part must be listed"
            ),
            other => panic!("expected Disconnected after the drop, got {other:?}"),
        }
    }

    /// After the client's first request that asks for something (as a server reads it), a
    /// slot update; then, on even calls, a dropped connection, and on odd calls an open
    /// stream that keeps reading requests.
    fn drop_after_one_slot(call: usize, requests: Streaming<SubscribeRequest>) -> UpdateStream {
        let slot = SubscribeUpdate {
            filters: vec!["slots".to_string()],
            update_oneof: Some(UpdateOneof::Slot(SubscribeUpdateSlot {
                slot: call as u64 + 1,
                ..Default::default()
            })),
            created_at: None,
        };
        let first_request = stream::once(async move {
            let mut requests = requests;
            while let Some(Ok(request)) = requests.next().await {
                if request != SubscribeRequest::default() {
                    break;
                }
            }
            requests
        });
        Box::pin(first_request.flat_map(move |requests| {
            let tail: UpdateStream = if call.is_multiple_of(2) {
                Box::pin(stream::iter(vec![Err(Status::unavailable(
                    "connection reset",
                ))]))
            } else {
                Box::pin(stream::once(async move {
                    let mut requests = requests;
                    while let Some(Ok(_)) = requests.next().await {}
                    futures::future::pending::<()>().await;
                    Err(Status::cancelled("unreachable"))
                }))
            };
            stream::iter(vec![Ok(slot.clone())]).chain(tail)
        }))
    }

    /// Reconnect latency: from the last update of a dropped connection to the first update
    /// of the next one, as the receiver sees them, with the runner's own settings.
    ///
    /// `cargo test -p geyser-rs --release -- --ignored --nocapture bench_reconnect_gap`
    #[tokio::test]
    #[ignore]
    async fn bench_reconnect_gap() {
        let mut gaps = Vec::new();
        for _ in 0..20 {
            let (endpoint, _calls, server) = serve(Arc::new(drop_after_one_slot)).await;
            let request = SubscribeRequest {
                slots: [("slots".to_string(), Default::default())].into(),
                ..Default::default()
            };
            let (events_tx, mut events_rx) = mpsc::channel(8);
            let runner = tokio::spawn(super::run_geyser_stream(
                endpoint,
                None,
                request,
                Arc::new(AtomicU64::new(0)),
                events_tx,
            ));
            let mut first = None;
            while let Ok(Some(event)) =
                tokio::time::timeout(Duration::from_secs(10), events_rx.recv()).await
            {
                if let StreamEvent::Update(_) = event {
                    match first {
                        None => first = Some(tokio::time::Instant::now()),
                        Some(at) => {
                            gaps.push(at.elapsed());
                            break;
                        }
                    }
                }
            }
            runner.abort();
            server.abort();
        }
        gaps.sort();
        println!(
            "reconnect gap over {} runs: median {:?}, min {:?}, max {:?}",
            gaps.len(),
            gaps[gaps.len() / 2],
            gaps[0],
            gaps[gaps.len() - 1]
        );
    }
}
