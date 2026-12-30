use super::{run_with_timing, StreamEvent, Timing};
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
    SubscribeUpdateAccount, SubscribeUpdateAccountInfo, SubscribeUpdatePing,
};
use solana_stream_sdk::GeyserBackoff;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;
use tonic::transport::server::TcpIncoming;
use tonic::transport::Server;
use tonic::{Request, Response, Status, Streaming};

/// The message yellowstone-grpc-geyser 17 sends with the status, in its shape.
pub(super) const SERVER_MESSAGE: &str =
    "request too large: 70000 bytes exceeds max_decoding_message_size of 65536 bytes";

pub(super) type UpdateStream = BoxStream<'static, Result<SubscribeUpdate, Status>>;
pub(super) type Script =
    Arc<dyn Fn(usize, Streaming<SubscribeRequest>) -> UpdateStream + Send + Sync>;

/// A Geyser server whose `Subscribe` streams come from `script`, called with the
/// 0-based number of the call and the client's request stream.
pub(super) struct MockGeyser {
    subscribe_calls: Arc<AtomicUsize>,
    script: Script,
    /// The answer to `GetSlot`; without one, unary calls are disabled.
    slot: Option<u64>,
}

/// Ends a `Subscribe` stream with RESOURCE_EXHAUSTED when the first request that asks
/// for something arrives, as a 17.0.0 server does for a request over its
/// `max_decoding_message_size`. The empty request `subscribe()` sends first passes.
pub(super) fn reject_with_resource_exhausted(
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

pub(super) async fn serve(
    script: Script,
    slot: Option<u64>,
) -> (String, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let subscribe_calls = Arc::new(AtomicUsize::new(0));
    let incoming = TcpIncoming::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let addr = incoming.local_addr().unwrap();
    let geyser = MockGeyser {
        subscribe_calls: subscribe_calls.clone(),
        script,
        slot,
    };
    let server = tokio::spawn(async move {
        let _ = Server::builder()
            .add_service(GeyserServer::new(geyser))
            .serve_with_incoming(incoming)
            .await;
    });
    (format!("http://{addr}"), subscribe_calls, server)
}

pub(super) fn timing(stream_retries: u32, idle_timeout: Duration) -> Timing {
    Timing {
        reconnect_backoff: GeyserBackoff::new(Duration::from_millis(1), 1.0, stream_retries),
        idle_timeout,
        resubscribe_delay: Duration::from_millis(10),
    }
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

    async fn ping(&self, _request: Request<PingRequest>) -> Result<Response<PongResponse>, Status> {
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
        match self.slot {
            Some(slot) => Ok(Response::new(GetSlotResponse { slot })),
            None => unimplemented(),
        }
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
pub(super) fn describe<T: std::fmt::Debug>(value: T) -> String {
    format!("{value:?}")
}

pub(super) fn update(filter: &str, update: UpdateOneof) -> Result<SubscribeUpdate, Status> {
    Ok(SubscribeUpdate {
        filters: vec![filter.to_string()],
        update_oneof: Some(update),
        created_at: None,
    })
}

pub(super) fn account(slot: u64) -> Result<SubscribeUpdate, Status> {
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

pub(super) fn ping() -> Result<SubscribeUpdate, Status> {
    update("", UpdateOneof::Ping(SubscribeUpdatePing {}))
}

pub(super) fn dropped() -> Result<SubscribeUpdate, Status> {
    Err(Status::unavailable("connection reset"))
}

/// Runs the runner against a server that answers its n-th subscription with `answer(n)`,
/// until it subscribed `calls` times. Returns the `from_slot` of each subscription, and
/// the events as text.
pub(super) async fn run_until(
    calls: usize,
    stream_retries: u32,
    idle_timeout: Duration,
    request: SubscribeRequest,
    server_slot: Option<u64>,
    answer: fn(usize) -> UpdateStream,
) -> (Vec<Option<u64>>, Vec<String>) {
    let from_slots = Arc::new(Mutex::new(Vec::new()));
    let recorded = from_slots.clone();
    let (endpoint, _calls, server) = serve(
        Arc::new(move |call, mut requests| {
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
        }),
        server_slot,
    )
    .await;
    let (events_tx, mut events_rx) = mpsc::channel(64);
    let runner = tokio::spawn(run_with_timing(
        endpoint,
        None,
        SubscribeRequest {
            accounts: [("accounts".to_string(), Default::default())].into(),
            ..request
        },
        events_tx,
        timing(stream_retries, idle_timeout),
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

pub(super) fn refuse(slot: u64, oldest: u64) -> UpdateStream {
    Box::pin(stream::iter([Err(Status::out_of_range(format!(
        "broadcast from {slot} is not available, last available: {oldest}"
    )))]))
}
