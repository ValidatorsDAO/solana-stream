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
