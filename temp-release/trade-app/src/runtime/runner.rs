use anyhow::Context;
use backoff::backoff::Backoff;
use backoff::{future::retry, ExponentialBackoff};
use futures::{SinkExt, StreamExt};
use log::{error, warn};
use solana_stream_sdk::yellowstone_grpc_proto::geyser::SubscribeRequestPing;
use solana_stream_sdk::{
    GeyserGrpcClient, GeyserGrpcClientError, GeyserSubscribeRequest, GeyserSubscribeUpdate,
    GeyserUpdateOneof,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::{error::Elapsed, timeout, Instant};
use tonic::transport::ClientTlsConfig;
use tonic::{Code, Status};

/// Reconnect when nothing arrived for this long. A connection can stop delivering without an
/// error (a NAT entry expired, a host went away). Yellowstone gRPC servers ping every 10 s,
/// so a longer silence means the connection is gone. Keep it well below the window a server
/// replays (150 slots by default, about 60 s).
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// The largest update to accept. tonic stops at 4 MiB, and a full block can be larger.
const MAX_UPDATE_BYTES: usize = 64 * 1024 * 1024;

/// How long a server may keep refusing a position, for a reason that does not name it, before
/// it is given up. Servers replay the last 1 to 2 minutes, so by then nothing is left to lose.
const REFUSED_FOR: Duration = Duration::from_secs(120);

/// An attempt that lived longer was not refused.
const REFUSAL: Duration = Duration::from_secs(30);

/// A server can count a connection that went silent until it notices, too.
const SILENT_CONNECTION_COUNTS: Duration = Duration::from_secs(120);

/// Streams updates into `updates_tx`, reconnecting with `from_slot` after every
/// disconnect or silence. When the server no longer has that slot, it logs a warning and
/// continues at the live tip, not at the oldest slot the server has: this app trades on what
/// it receives, and should not act on minute-old events. Returns only when the server rejects
/// the subscription in a way a reconnect cannot fix; the error carries the
/// server's message.
pub async fn run_geyser_stream(
    grpc_endpoint: String,
    x_token: Option<String>,
    request: GeyserSubscribeRequest,
    tracked_slot: Arc<AtomicU64>,
    updates_tx: mpsc::Sender<GeyserSubscribeUpdate>,
) -> anyhow::Result<()> {
    run_with_idle_timeout(
        grpc_endpoint,
        x_token,
        request,
        tracked_slot,
        updates_tx,
        IDLE_TIMEOUT,
    )
    .await
}

async fn run_with_idle_timeout(
    grpc_endpoint: String,
    x_token: Option<String>,
    request: GeyserSubscribeRequest,
    tracked_slot: Arc<AtomicU64>,
    updates_tx: mpsc::Sender<GeyserSubscribeUpdate>,
    idle_timeout: Duration,
) -> anyhow::Result<()> {
    let mut reconnect_backoff = ExponentialBackoff {
        max_elapsed_time: None,
        ..ExponentialBackoff::default()
    };

    let mut silent_connection_until = Instant::now();
    let mut refused_at = None;

    loop {
        let started = Instant::now();
        let slot_before = tracked_slot.load(Ordering::Relaxed);
        let stream_result = {
            let grpc_endpoint = grpc_endpoint.clone();
            let x_token = x_token.clone();
            let request = request.clone();
            let tracked_slot = tracked_slot.clone();
            let updates_tx = updates_tx.clone();

            async move {
                let mut client = retry(
                    ExponentialBackoff {
                        max_elapsed_time: None,
                        ..ExponentialBackoff::default()
                    },
                    || {
                        let grpc_endpoint = grpc_endpoint.clone();
                        let x_token = x_token.clone();
                        async move {
                            let mut builder =
                                GeyserGrpcClient::build_from_shared(grpc_endpoint.clone())?
                                    .max_decoding_message_size(MAX_UPDATE_BYTES);
                            if let Some(token) = x_token {
                                builder = builder.x_token(Some(token))?;
                            }
                            if grpc_endpoint.starts_with("https://") {
                                builder = builder
                                    .tls_config(ClientTlsConfig::new().with_native_roots())?;
                            }
                            builder
                                .connect_timeout(idle_timeout)
                                .connect()
                                .await
                                .map_err(backoff::Error::transient)
                        }
                    },
                )
                .await?;

                let mut subscribe_request = request.clone();
                let resume_from_slot = tracked_slot.load(Ordering::Relaxed);
                subscribe_request.from_slot = if resume_from_slot > 0 {
                    Some(resume_from_slot.saturating_sub(1))
                } else {
                    None
                };

                let (mut sink, mut stream) = timeout(idle_timeout, client.subscribe())
                    .await
                    .context("subscribing took too long")??;
                sink.send(subscribe_request).await?;

                while let Some(message) =
                    timeout(idle_timeout, stream.next())
                        .await
                        .with_context(|| {
                            format!("nothing received for {idle_timeout:?}, not even a ping")
                        })?
                {
                    match message {
                        Ok(update) => {
                            if matches!(update.update_oneof, Some(GeyserUpdateOneof::Ping(_))) {
                                if let Err(err) = sink
                                    .send(GeyserSubscribeRequest {
                                        ping: Some(SubscribeRequestPing { id: 1 }),
                                        ..Default::default()
                                    })
                                    .await
                                {
                                    warn!("Failed to respond to ping: {:?}", err);
                                    break;
                                }
                                continue;
                            }

                            if matches!(update.update_oneof, Some(GeyserUpdateOneof::Pong(_))) {
                                continue;
                            }

                            update_tracked_slot(&update, &tracked_slot);

                            if let Err(err) = updates_tx.try_send(update) {
                                warn!("Dropping update due to full channel: {:?}", err);
                            }
                        }
                        Err(e) => {
                            return Err(anyhow::Error::from(e));
                        }
                    }
                }

                Ok::<(), anyhow::Error>(())
            }
        }
        .await;

        // The stream made progress: the next failure starts with a short delay again.
        let progressed = tracked_slot.load(Ordering::Relaxed) > slot_before;
        if progressed {
            reconnect_backoff.reset();
            silent_connection_until = Instant::now();
        }
        let e = match stream_result {
            Ok(()) => anyhow::anyhow!("the server ended the stream"),
            Err(e) => e,
        };
        // Right after a silence, a limit on streams can still count the old connection. The
        // time starts when the server answers again.
        let now = Instant::now();
        let status = status_of(&e);
        let silent = e.is::<Elapsed>();
        let exhausted = status.filter(|s| s.code() == Code::ResourceExhausted);
        if silent || (exhausted.is_none() && now < silent_connection_until) {
            silent_connection_until = now + SILENT_CONNECTION_COUNTS;
        }
        if let Some(status) = exhausted.filter(|_| now >= silent_connection_until) {
            return Err(anyhow::anyhow!(
                "the gRPC server ended the subscription with {:?}: {}. Not reconnecting: \
                 the server rejects the same request again. Send a smaller request \
                 (fewer filters, accounts or owners), or split it across connections.",
                status.code(),
                status.message()
            ));
        }

        let had_position = tracked_slot.load(Ordering::Relaxed) > 0;
        // A server that is not there for now says nothing about the position.
        let refused = !progressed
            && exhausted.is_none()
            && status.is_none_or(|s| s.code() != Code::Unavailable)
            && (silent || now - started < REFUSAL);
        if !refused {
            refused_at = None;
        }
        let refused_long = refused && now - *refused_at.get_or_insert(now) >= REFUSED_FOR;
        let named = status.is_some_and(refuses_position);
        if had_position && (named || refused_long) {
            warn!(
                "The server does not replay from the slot to resume from ({e:#}). Continuing \
                 at the live tip: the updates in between are lost."
            );
            tracked_slot.store(0, Ordering::Relaxed);
            refused_at = None;
            if named {
                reconnect_backoff.reset();
            }
        } else {
            error!("Failed to handle stream: {:?}", e);
            if !had_position {
                warn!("No slot to resume from: updates may be missing.");
            }
        }

        if let Some(delay) = reconnect_backoff.next_backoff() {
            tokio::time::sleep(delay).await;
        } else {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
}

/// The server's status in `error`.
fn status_of(error: &anyhow::Error) -> Option<&Status> {
    error.chain().find_map(|cause| {
        cause.downcast_ref::<Status>().or_else(|| {
            match cause.downcast_ref::<GeyserGrpcClientError>() {
                Some(GeyserGrpcClientError::TonicStatus(status)) => Some(status),
                _ => None,
            }
        })
    })
}

/// Whether the server says that it cannot replay from the slot it was asked for. It gives the
/// same answer from then on. The status code differs between servers and between their
/// versions, so the words decide.
fn refuses_position(status: &Status) -> bool {
    let message = status.message();
    [
        // Yellowstone gRPC, then without a replay window
        "is not available, last available: ",
        "from_slot is not supported",
        // Richat
        "first available slot: ",
        "failed to get replay position for slot",
        "replay `from_slot` available only for",
        "blocks are not possible to replay",
    ]
    .iter()
    .any(|words| message.contains(words))
        // LaserStream. Richat uses this code for a client that reads too slowly, too.
        || (status.code() == Code::DataLoss && !["lagged", "closed"].contains(&message))
}

fn update_tracked_slot(update: &GeyserSubscribeUpdate, tracked_slot: &AtomicU64) {
    let maybe_slot = match &update.update_oneof {
        Some(GeyserUpdateOneof::Transaction(tx)) => Some(tx.slot),
        Some(GeyserUpdateOneof::Slot(slot)) => Some(slot.slot),
        Some(GeyserUpdateOneof::Block(block)) => Some(block.slot),
        Some(GeyserUpdateOneof::BlockMeta(block_meta)) => Some(block_meta.slot),
        Some(GeyserUpdateOneof::Account(account)) => Some(account.slot),
        Some(GeyserUpdateOneof::Entry(entry)) => Some(entry.slot),
        Some(GeyserUpdateOneof::TransactionStatus(tx)) => Some(tx.slot),
        Some(GeyserUpdateOneof::BlockFooter(footer)) => Some(footer.slot),
        Some(GeyserUpdateOneof::EntryUpdateParent(parent)) => Some(parent.slot),
        _ => None,
    };

    if let Some(slot) = maybe_slot {
        tracked_slot.fetch_max(slot, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::{refuses_position, run_with_idle_timeout, IDLE_TIMEOUT};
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
        SubscribeUpdateGossip, SubscribeUpdatePing, SubscribeUpdateSlot,
    };
    use std::sync::atomic::AtomicU64;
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

    /// Answers its n-th subscription with `answer(n)` when the first request that asks for
    /// something arrives, and records that request's `from_slot`. The empty request
    /// `subscribe()` sends first passes.
    struct MockGeyser {
        from_slots: Arc<Mutex<Vec<Option<u64>>>>,
        answer: fn(usize) -> UpdateStream,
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
            let mut requests = request.into_inner();
            let from_slots = self.from_slots.clone();
            let answer = self.answer;
            let updates = stream::once(async move {
                let mut call = 0;
                while let Some(Ok(request)) = requests.next().await {
                    if request != SubscribeRequest::default() {
                        let mut from_slots = from_slots.lock().unwrap();
                        call = from_slots.len();
                        from_slots.push(request.from_slot);
                        break;
                    }
                }
                // The answer keeps the request stream open, as a server does.
                answer(call).map(move |item| {
                    let _open = &requests;
                    item
                })
            });
            Ok(Response::new(Box::pin(updates.flatten())))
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

    /// Runs the runner against `answer` until it returns or has subscribed `calls` times.
    /// Returns the `from_slot` of each subscription and what the runner returned, if it did.
    async fn run_until(
        calls: usize,
        idle_timeout: Duration,
        answer: fn(usize) -> UpdateStream,
    ) -> (Vec<Option<u64>>, Option<String>) {
        let from_slots = Arc::new(Mutex::new(Vec::new()));
        let incoming = TcpIncoming::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = incoming.local_addr().unwrap();
        let server = tokio::spawn(
            Server::builder()
                .add_service(GeyserServer::new(MockGeyser {
                    from_slots: from_slots.clone(),
                    answer,
                }))
                .serve_with_incoming(incoming),
        );

        let (updates_tx, _updates_rx) = mpsc::channel(8);
        let request = SubscribeRequest {
            slots: [("slots".to_string(), Default::default())].into(),
            ..Default::default()
        };
        let runner = tokio::spawn(run_with_idle_timeout(
            format!("http://{addr}"),
            None,
            request,
            Arc::new(AtomicU64::new(0)),
            updates_tx,
            idle_timeout,
        ));

        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !runner.is_finished()
            && from_slots.lock().unwrap().len() < calls
            && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let outcome = if runner.is_finished() {
            Some(describe(runner.await.unwrap()))
        } else {
            runner.abort();
            None
        };
        server.abort();
        let from_slots = from_slots.lock().unwrap().clone();
        (from_slots, outcome)
    }

    fn update(update: UpdateOneof) -> Result<SubscribeUpdate, Status> {
        Ok(SubscribeUpdate {
            update_oneof: Some(update),
            ..Default::default()
        })
    }

    fn slot(slot: u64) -> Result<SubscribeUpdate, Status> {
        update(UpdateOneof::Slot(SubscribeUpdateSlot {
            slot,
            ..Default::default()
        }))
    }

    #[tokio::test]
    async fn resource_exhausted_stops_the_runner_with_the_server_message() {
        let (from_slots, outcome) = run_until(2, IDLE_TIMEOUT, |_| {
            Box::pin(stream::iter([Err(Status::resource_exhausted(
                SERVER_MESSAGE,
            ))]))
        })
        .await;
        assert_eq!(
            from_slots.len(),
            1,
            "the runner subscribed again after RESOURCE_EXHAUSTED"
        );
        let outcome = outcome.expect("the runner did not stop on RESOURCE_EXHAUSTED");
        assert!(
            outcome.contains(SERVER_MESSAGE) && outcome.contains("ResourceExhausted"),
            "the runner did not report the server's status and message: {outcome}"
        );
    }

    #[test]
    fn the_words_of_each_server_for_a_slot_it_cannot_replay_from() {
        for status in [
            Status::out_of_range("broadcast from 100 is not available, last available: 250"),
            Status::internal("from_slot is not supported"),
            Status::invalid_argument("first available slot: 250"),
            Status::invalid_argument("failed to get replay position for slot 100"),
            Status::invalid_argument(
                "replay `from_slot` available only for `processed` commitment",
            ),
            Status::invalid_argument("blocks are not possible to replay"),
            Status::data_loss(""),
        ] {
            assert!(refuses_position(&status), "{status}");
        }
        for status in [
            Status::out_of_range("Error, decoded message length too large"),
            // Richat, to a client that reads too slowly.
            Status::data_loss("lagged"),
        ] {
            assert!(!refuses_position(&status), "{status}");
        }
    }

    #[tokio::test]
    async fn a_position_the_server_no_longer_has_is_given_up() {
        let (from_slots, _) = run_until(3, IDLE_TIMEOUT, |call| match call {
            0 => Box::pin(stream::iter([
                slot(500),
                Err(Status::unavailable("connection reset")),
            ])),
            1 => Box::pin(stream::iter([Err(Status::out_of_range(
                "broadcast from 499 is not available, last available: 700",
            ))])),
            _ => Box::pin(stream::pending()),
        })
        .await;
        assert_eq!(from_slots, [None, Some(499), None]);
    }

    #[tokio::test]
    async fn a_stream_that_falls_silent_is_replaced_and_pings_alone_keep_it() {
        let started = tokio::time::Instant::now();
        let (from_slots, _) = run_until(3, Duration::from_millis(400), |call| match call {
            0 => {
                let pings = stream::iter(0..5).then(|_| async {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    update(UpdateOneof::Ping(SubscribeUpdatePing {}))
                });
                Box::pin(
                    stream::iter([slot(500)])
                        .chain(pings)
                        .chain(stream::pending()),
                )
            }
            // The server still counts the silent connection against a limit.
            1 => Box::pin(stream::iter([Err(Status::resource_exhausted(
                "too many streams",
            ))])),
            _ => Box::pin(stream::pending()),
        })
        .await;
        assert_eq!(from_slots, [None, Some(499), Some(499)]);
        // 750 ms of pings, then 400 ms of silence, before the runner's own delays.
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_millis(1100),
            "replaced after {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn the_delay_starts_over_after_a_stream_that_made_progress() {
        let started = tokio::time::Instant::now();
        let (from_slots, _) = run_until(8, IDLE_TIMEOUT, |call| {
            Box::pin(stream::iter([
                slot(500 + call as u64),
                Err(Status::unavailable("connection reset")),
            ]))
        })
        .await;
        assert_eq!(from_slots.len(), 8);
        // Seven delays of 0.25 s to 0.75 s. Growing by half each time, they take 8 s or more.
        let elapsed = started.elapsed();
        assert!(elapsed < Duration::from_secs(6), "took {elapsed:?}");
    }
}
