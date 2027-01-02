//! A server that plays a case: Geyser or Shreds streams that end, fall silent, refuse a position,
//! repeat or reorder updates. The same file gives every client the same streams. Shreds come over
//! gRPC and QUIC.

use std::{
    error::Error,
    io::Write,
    net::UdpSocket,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

use futures::{stream, FutureExt, Stream, StreamExt, TryStreamExt};
use serde_json::json;
use solana_stream_sdk::{
    shredstream_proto::shredstream_proxy_server::ShredstreamProxyServer,
    yellowstone_grpc_proto::prelude::{
        geyser_server::{Geyser, GeyserServer},
        *,
    },
};
use tokio::{
    net::TcpListener,
    time::{sleep_until, Instant},
};
use tokio_stream::wrappers::TcpListenerStream;
use tonic::{Code, Request, Response, Status, Streaming};

pub mod case;
mod quic;
mod shreds;
mod updates;
use case::{Case, Service};
pub use quic::CERTIFICATE;
pub use updates::TRANSACTIONS;

type Updates<T> = Pin<Box<dyn Stream<Item = Result<T, Status>> + Send>>;

#[derive(Clone)]
struct Player {
    case: Arc<Case>,
    subscriptions: Arc<AtomicUsize>,
}

/// Takes a port for [`play`]. With port 0 it is one whose number is free for UDP too.
pub async fn listen(address: &str) -> std::io::Result<TcpListener> {
    loop {
        let listener = TcpListener::bind(address).await?;
        if !address.ends_with(":0") || UdpSocket::bind(listener.local_addr()?).is_ok() {
            return Ok(listener);
        }
    }
}

/// Plays `case` to every client of `listener`, until the process ends. A Shreds case is there over
/// QUIC too, at the UDP port with the same number.
pub async fn play(case: Case, listener: TcpListener) -> Result<(), Box<dyn Error + Send + Sync>> {
    let (service, address) = (case.service, listener.local_addr()?);
    let player = Player {
        case: Arc::new(case),
        subscriptions: Arc::default(),
    };
    // Without this, TCP holds small updates back until the client has answered the last ones.
    let connections = TcpListenerStream::new(listener).and_then(|connection| async {
        connection.set_nodelay(true)?;
        Ok(connection)
    });
    let mut server = tonic::transport::Server::builder();
    let router = match service {
        Service::Geyser => server.add_service(GeyserServer::new(player)),
        Service::Shredstream => {
            tokio::spawn(quic::serve(player.clone(), quic::listen(address)?));
            server.add_service(ShredstreamProxyServer::new(player))
        }
    };
    router.serve_with_incoming(connections).await?;
    Ok(())
}

/// Prints a line. A reader that closed the pipe does not stop the server.
pub fn report(line: &serde_json::Value) {
    let _ = writeln!(std::io::stdout(), "{line}");
}

impl Player {
    /// The next stream of the case, with the messages that `messages` makes of a slot. It is
    /// told whether the stream ends in the middle of that slot.
    fn next<T: Send + 'static>(
        &self,
        from_slot: Option<u64>,
        addresses: usize,
        messages: impl Fn(u64, bool) -> Vec<T> + Send + 'static,
    ) -> Result<Updates<T>, Status> {
        let number = self.subscriptions.fetch_add(1, Ordering::Relaxed);
        report(&json!({ "stream": number, "from_slot": from_slot, "addresses": addresses }));
        if let Some(wanted) = self.case.addresses.filter(|wanted| *wanted != addresses) {
            return Err(Status::invalid_argument(format!(
                "the case wants {wanted} addresses in the filters, not {addresses}"
            )));
        }
        let stream = self.case.stream(number).clone();
        let second = Duration::from_secs(1);
        let pause = stream.per_second.map(|slots| second / slots);
        let start = Instant::now();
        let slots = stream.slots(from_slot)?;
        if let (true, Some(end)) = (slots.is_empty(), &stream.end) {
            return Err(Status::new(end.code(), &end.message));
        }
        let slots = stream::iter(slots).zip(stream::iter(0..));
        let slots = slots.then(move |(slot, number)| async move {
            if let Some(pause) = pause {
                sleep_until(start + pause * number).await;
            }
            slot
        });
        let updates = slots.flat_map(move |slot| {
            let cut_short = stream.cut_short && slot == stream.until;
            stream::iter(messages(slot, cut_short)).map(Ok)
        });
        Ok(match stream.end {
            None => updates.chain(stream::pending()).boxed(),
            Some(end) => match end.code() {
                Code::Ok => updates.boxed(),
                code => {
                    let status = Status::new(code, end.message);
                    updates.chain(stream::iter([Err(status)])).boxed()
                }
            },
        })
    }
}

/// The first request with a filter. The official clients send an empty one before, and wait
/// for the answer to it. A server skips those, and pings.
async fn first_request(
    requests: &mut Streaming<SubscribeRequest>,
) -> Result<SubscribeRequest, Status> {
    while let Some(request) = requests.message().await? {
        let ping = request.ping;
        if request
            != (SubscribeRequest {
                ping,
                ..Default::default()
            })
        {
            return Ok(request);
        }
    }
    Err(Status::invalid_argument("the client sent no request"))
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
        let player = self.clone();
        let updates = async move {
            let request = first_request(&mut requests).await?;
            // Read the pings of the client, so that its side stays open.
            tokio::spawn(async move { while let Ok(Some(_)) = requests.message().await {} });
            let accounts = request.accounts.values().map(|filter| filter.account.len());
            let transactions = request.transactions.values();
            let transactions = transactions.map(|filter| filter.account_include.len());
            let addresses = accounts.chain(transactions).sum();
            player.next(request.from_slot, addresses, move |slot, cut_short| {
                updates::of_slot(&request, slot, cut_short)
            })
        };
        Ok(Response::new(updates.into_stream().try_flatten().boxed()))
    }

    async fn get_slot(
        &self,
        _: Request<GetSlotRequest>,
    ) -> Result<Response<GetSlotResponse>, Status> {
        let next = self.subscriptions.load(Ordering::Relaxed);
        let slot = self.case.stream(next).live;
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
