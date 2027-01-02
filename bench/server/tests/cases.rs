//! Plays the case files to clients, in the process of the test.

use std::{collections::BTreeSet, path::Path, time::Duration};

use futures::{SinkExt, StreamExt};
use solana_stream_sdk::{
    decode_entries,
    shredstream_proto::{Entry, SubscribeEntriesRequest},
    yellowstone_grpc_proto::prelude::{
        geyser_client::GeyserClient, subscribe_update::UpdateOneof, GetSlotRequest,
        SubscribeRequest, SubscribeRequestFilterAccounts, SubscribeRequestFilterTransactions,
        SubscribeUpdate,
    },
    GeyserGrpcClient, GeyserReconnectEvent, ShredsFilter, ShredstreamClient, SolanaStreamError,
};
use stream_cases::{
    case::{Case, End, Service},
    play, TRANSACTIONS,
};
use tokio::{net::TcpListener, sync::mpsc, time::timeout};
use tokio_stream::wrappers::ReceiverStream;
use tonic::{Code, Status, Streaming};

/// The local server answers at once, so this much silence is an end of the stream.
const SILENCE: Duration = Duration::from_millis(500);

/// How long the official client may take for its next update, reconnecting included.
const PATIENCE: Duration = Duration::from_secs(10);

/// A slot and the index of a transaction in it.
type Seen = Vec<(u64, u8)>;

fn cases() -> impl Iterator<Item = (String, Case)> {
    let folder = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../cases"));
    std::fs::read_dir(folder).unwrap().filter_map(|file| {
        let path = file.unwrap().path();
        let name = path.file_stem()?.to_str()?.to_owned();
        (path.extension()? == "json").then(|| (name, Case::read(&path)))
    })
}

fn case(name: &str) -> Case {
    cases().find(|(other, _)| other == name).unwrap().1
}

async fn serve(case: &Case) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(play(case.clone(), listener));
    url
}

/// Whether the application has every transaction of the slots it must have.
fn has_the_result(case: &Case, seen: &Seen, transactions: u8) -> bool {
    let seen: BTreeSet<_> = seen.iter().collect();
    let slots = case.result.slots.iter().flat_map(|[from, to]| *from..=*to);
    slots
        .flat_map(|slot| (0..transactions).map(move |index| (slot, index)))
        .all(|transaction| seen.contains(&transaction))
}

/// The transaction of an update. Its signature and its bank have to name the same slot.
fn transaction(update: SubscribeUpdate) -> Option<(u64, u8)> {
    let UpdateOneof::Transaction(update) = update.update_oneof? else {
        return None;
    };
    let signature = update.transaction.unwrap().signature;
    assert_eq!(signature[..8], update.slot.to_le_bytes());
    assert_eq!(update.bank_id, update.slot);
    Some((update.slot, signature[8]))
}

/// The transaction of a Shreds message, whose signature has to name its slot.
fn shreds_transaction(message: Entry) -> Option<(u64, u8)> {
    let entries = decode_entries(&message.entries).unwrap();
    let signature = entries[0].transactions[0].signatures[0];
    assert_eq!(signature.as_ref()[..8], message.slot.to_le_bytes());
    Some((message.slot, signature.as_ref()[8]))
}

fn request(addresses: usize, from_slot: Option<u64>) -> SubscribeRequest {
    let accounts = SubscribeRequestFilterAccounts {
        account: (0..addresses).map(|i| format!("{i:044}")).collect(),
        ..Default::default()
    };
    let transactions = SubscribeRequestFilterTransactions::default();
    SubscribeRequest {
        from_slot,
        accounts: [("accounts".to_owned(), accounts)].into(),
        transactions: [("transactions".to_owned(), transactions)].into(),
        ..Default::default()
    }
}

fn shreds_request(addresses: usize) -> SubscribeEntriesRequest {
    let addresses = (0..addresses).map(|i| format!("{i:044}"));
    ShredsFilter::for_accounts(addresses).to_entries_request()
}

/// Reads a stream to its end. Returns its status, or `None` after a silence.
async fn read<T>(
    mut stream: Streaming<T>,
    transaction: impl Fn(T) -> Option<(u64, u8)>,
    seen: &mut Seen,
) -> Option<Status> {
    loop {
        match timeout(SILENCE, stream.message()).await {
            Err(_) => return None,
            Ok(Ok(None)) => return Some(Status::ok("")),
            Ok(Ok(Some(message))) => seen.extend(transaction(message)),
            Ok(Err(status)) => return Some(status),
        }
    }
}

fn assert_end(end: &Option<End>, status: &Option<Status>, name: &str) {
    let wanted = end.as_ref().map(|end| (end.code(), &end.message[..]));
    let got = status.as_ref().map(|s| (s.code(), s.message()));
    assert_eq!(got, wanted, "{name}");
}

/// A client that does what the cases ask of one. It continues `skip` slots after the one it
/// was in: a good client has 0 there. Returns what it has and whether it says that updates
/// may be missing.
async fn geyser(case: &Case, name: &str, skip: u64) -> (Seen, bool) {
    let mut client = GeyserClient::connect(serve(case).await).await.unwrap();
    let (mut seen, mut missed, mut position) = (Seen::new(), false, None);
    let mut number = 0;
    loop {
        let stream = case.stream(number);
        let slot = client.get_slot(GetSlotRequest::default()).await.unwrap();
        assert_eq!(slot.into_inner().slot, stream.live, "{name}");
        let (requests, receiver) = mpsc::channel(1);
        let addresses = case.addresses.unwrap_or(1);
        requests.send(request(addresses, position)).await.unwrap();
        let updates = client.subscribe(ReceiverStream::new(receiver)).await;
        let status = read(updates.unwrap().into_inner(), transaction, &mut seen).await;
        let refused = status.as_ref().is_some_and(|status| match status.code() {
            Code::OutOfRange => true,
            // The code alone does not say it: see geyser-lagged.
            Code::Internal => status.message() == "from_slot is not supported",
            _ => false,
        });
        number += 1;
        if refused {
            assert!(position.is_some(), "{name}");
            (position, missed) = (None, true);
            continue;
        }
        assert_end(&stream.end, &status, name);
        if number >= case.streams.len() {
            return (seen, missed);
        }
        position = seen.iter().map(|(slot, _)| slot + skip).max();
    }
}

async fn shreds(case: &Case, name: &str) -> (Seen, bool) {
    let mut client = ShredstreamClient::connect(serve(case).await).await.unwrap();
    let mut seen = Seen::new();
    for stream in &case.streams {
        let request = shreds_request(case.addresses.unwrap_or(1));
        let status = match client.subscribe_entries(request).await {
            Ok(updates) => read(updates, shreds_transaction, &mut seen).await,
            Err(SolanaStreamError::Status(status)) => Some(status),
            Err(error) => panic!("{name}: {error}"),
        };
        assert_end(&stream.end, &status, name);
    }
    (seen, case.streams.len() > 1)
}

#[tokio::test]
async fn a_client_that_follows_the_cases_gets_their_results() {
    let mut played = 0;
    for (name, case) in cases() {
        let (transactions, (seen, missed)) = match case.service {
            Service::Geyser => (TRANSACTIONS, geyser(&case, &name, 0).await),
            Service::Shredstream => (1, shreds(&case, &name).await),
        };
        assert!(has_the_result(&case, &seen, transactions), "{name}");
        assert_eq!(missed, case.result.missed, "{name}");
        // The cases about order and repeats do bring slots out of order and more than once.
        let slots: Vec<_> = seen.iter().map(|(slot, _)| slot).collect();
        assert_eq!(!slots.is_sorted(), name == "geyser-reordered", "{name}");
        let times = seen.iter().filter(|other| **other == seen[0]).count();
        assert_eq!(times == 3, name == "geyser-repeated", "{name}");
        played += 1;
    }
    assert_eq!(played, 12);
}

#[tokio::test]
async fn a_client_that_leaves_something_out_fails_the_case() {
    // It continues after the slot it was in, which did not arrive whole.
    for name in ["geyser-cut", "geyser-lagged", "geyser-silence"] {
        let case = case(name);
        let (seen, _) = geyser(&case, name, 1).await;
        assert!(!has_the_result(&case, &seen, TRANSACTIONS), "{name}");
    }
    // It sends one address of 29,000.
    let mut client = GeyserClient::connect(serve(&case("geyser-long-list")).await)
        .await
        .unwrap();
    let requests = tokio_stream::iter([request(1, None)]);
    let updates = client.subscribe(requests).await.unwrap().into_inner();
    let status = read(updates, transaction, &mut Seen::new()).await.unwrap();
    assert_eq!(status.code(), Code::InvalidArgument);
}

#[tokio::test]
async fn the_official_client_plays_the_cases() {
    // `subscribe` opens the stream with an empty request, and the caller sends the real one.
    let reordered = case("geyser-reordered");
    let builder = GeyserGrpcClient::build_from_shared(serve(&reordered).await).unwrap();
    let mut client = builder.connect().await.unwrap();
    let (mut requests, mut updates) = client.subscribe().await.unwrap();
    requests.send(request(1, None)).await.unwrap();
    let mut seen = Seen::new();
    while !has_the_result(&reordered, &seen, TRANSACTIONS) {
        let update = timeout(PATIENCE, updates.next()).await;
        seen.extend(transaction(update.unwrap().unwrap().unwrap()));
    }

    // Its reconnecting stream continues from the slot it was in.
    for name in ["geyser-cut", "geyser-lagged"] {
        let case = case(name);
        let builder = GeyserGrpcClient::build_from_shared(serve(&case).await).unwrap();
        let mut client = builder.connect().await.unwrap();
        let first = request(1, None);
        let (_requests, mut events) = client.subscribe_with_reconnect(Some(first)).await.unwrap();
        let mut seen = Seen::new();
        while !has_the_result(&case, &seen, TRANSACTIONS) {
            let event = timeout(PATIENCE, events.next()).await.expect(name);
            if let GeyserReconnectEvent::Update(update) = event.unwrap().unwrap() {
                seen.extend(transaction(update));
            }
        }
    }
}
