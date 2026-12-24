//! A gRPC server that plays a case: Geyser or Shreds streams that end, fall silent, refuse a
//! position, repeat or reorder updates. The same file gives every client the same streams.

use std::{
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

use futures::{stream, Stream, StreamExt};
use serde_json::json;
use solana_stream_sdk::{
    shredstream_proto::{
        shredstream_proxy_server::{ShredstreamProxy, ShredstreamProxyServer},
        Entry, SubscribeEntriesRequest,
    },
    yellowstone_grpc_proto::prelude::{
        geyser_server::{Geyser, GeyserServer},
        *,
    },
};
use tokio::net::TcpListener;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::{Request, Response, Status, Streaming};

pub mod case;
mod updates;
use case::{Case, Service};

type Updates<T> = Pin<Box<dyn Stream<Item = Result<T, Status>> + Send>>;

#[derive(Clone)]
struct Player {
    case: Arc<Case>,
    subscriptions: Arc<AtomicUsize>,
}

/// Plays `case` to every client of `listener`, until the process ends.
pub async fn play(case: Case, listener: TcpListener) -> Result<(), tonic::transport::Error> {
    let service = case.service;
    let player = Player {
        case: Arc::new(case),
        subscriptions: Arc::default(),
    };
    let mut server = tonic::transport::Server::builder();
    let router = match service {
        Service::Geyser => server.add_service(GeyserServer::new(player)),
        Service::Shredstream => server.add_service(ShredstreamProxyServer::new(player)),
    };
    router
        .serve_with_incoming(TcpListenerStream::new(listener))
        .await
}

impl Player {
    /// The next stream of the case, with one message for each slot from `message`.
    fn next<T: Send + 'static>(
        &self,
        from_slot: Option<u64>,
        filters: serde_json::Value,
        message: impl Fn(u64) -> Vec<T> + Send + 'static,
    ) -> Result<Response<Updates<T>>, Status> {
        let number = self.subscriptions.fetch_add(1, Ordering::Relaxed);
        println!(
            "{}",
            json!({ "stream": number, "from_slot": from_slot, "filters": filters })
        );
        let stream = self
            .case
            .streams
            .get(number)
            .ok_or_else(|| Status::failed_precondition("the case has no more streams"))?;
        let slots = stream.slots(from_slot)?;
        let updates = stream::iter(slots).flat_map(move |slot| stream::iter(message(slot)).map(Ok));
        Ok(Response::new(match stream.end() {
            None => updates.chain(stream::pending()).boxed(),
            Some(Ok(())) => updates.boxed(),
            Some(Err(status)) => updates.chain(stream::iter([Err(status)])).boxed(),
        }))
    }
}

#[tonic::async_trait]
impl ShredstreamProxy for Player {
    type SubscribeEntriesStream = Updates<Entry>;

    async fn subscribe_entries(
        &self,
        request: Request<SubscribeEntriesRequest>,
    ) -> Result<Response<Self::SubscribeEntriesStream>, Status> {
        let accounts = request.get_ref().accounts.values();
        let filters = json!({ "accounts": accounts.map(|f| f.account.len()).sum::<usize>() });
        // A `Vec<Entry>` with nothing in it. The slot says which message this is.
        self.next(None, filters, |slot| {
            vec![Entry {
                slot,
                entries: vec![0; 8],
            }]
        })
    }
}

fn not_in_a_case<T>() -> Result<Response<T>, Status> {
    Err(Status::unimplemented("not part of a case"))
}

#[tonic::async_trait]
impl Geyser for Player {
    type SubscribeStream = Updates<SubscribeUpdate>;
    type SubscribeDeshredStream = Updates<SubscribeUpdateDeshred>;
    type SubscribeGossipStream = Updates<SubscribeUpdateGossip>;

    async fn subscribe(
        &self,
        request: Request<Streaming<SubscribeRequest>>,
    ) -> Result<Response<Self::SubscribeStream>, Status> {
        let mut requests = request.into_inner();
        let Some(request) = requests.message().await? else {
            return Err(Status::invalid_argument("no request"));
        };
        // Read the pings of the client, so that its side stays open.
        tokio::spawn(async move { while let Ok(Some(_)) = requests.message().await {} });
        let filters = json!({
            "accounts": request.accounts.values().map(|f| f.account.len()).sum::<usize>(),
            "transactions": request.transactions.values().map(|f| f.account_include.len()).sum::<usize>(),
        });
        self.next(request.from_slot, filters, move |slot| {
            updates::of_slot(&request, slot)
        })
    }

    async fn get_slot(
        &self,
        _: Request<GetSlotRequest>,
    ) -> Result<Response<GetSlotResponse>, Status> {
        let next = self.subscriptions.load(Ordering::Relaxed);
        let stream = self.case.streams.get(next).or(self.case.streams.last());
        let slot = stream.map_or(0, |stream| stream.live);
        Ok(Response::new(GetSlotResponse { slot }))
    }

    async fn get_version(
        &self,
        _: Request<GetVersionRequest>,
    ) -> Result<Response<GetVersionResponse>, Status> {
        let version = "stream-cases".to_owned();
        Ok(Response::new(GetVersionResponse { version }))
    }

    async fn ping(&self, request: Request<PingRequest>) -> Result<Response<PongResponse>, Status> {
        let count = request.get_ref().count;
        Ok(Response::new(PongResponse { count }))
    }

    async fn subscribe_deshred(
        &self,
        _: Request<Streaming<SubscribeDeshredRequest>>,
    ) -> Result<Response<Self::SubscribeDeshredStream>, Status> {
        not_in_a_case()
    }

    async fn subscribe_gossip(
        &self,
        _: Request<SubscribeGossipRequest>,
    ) -> Result<Response<Self::SubscribeGossipStream>, Status> {
        not_in_a_case()
    }

    async fn subscribe_replay_info(
        &self,
        _: Request<SubscribeReplayInfoRequest>,
    ) -> Result<Response<SubscribeReplayInfoResponse>, Status> {
        not_in_a_case()
    }

    async fn get_latest_blockhash(
        &self,
        _: Request<GetLatestBlockhashRequest>,
    ) -> Result<Response<GetLatestBlockhashResponse>, Status> {
        not_in_a_case()
    }

    async fn get_block_height(
        &self,
        _: Request<GetBlockHeightRequest>,
    ) -> Result<Response<GetBlockHeightResponse>, Status> {
        not_in_a_case()
    }

    async fn is_blockhash_valid(
        &self,
        _: Request<IsBlockhashValidRequest>,
    ) -> Result<Response<IsBlockhashValidResponse>, Status> {
        not_in_a_case()
    }
}
