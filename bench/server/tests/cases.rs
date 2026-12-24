//! Plays every case file to a plain client that does what the cases ask of one.

use std::{collections::BTreeSet, time::Duration};

use solana_stream_sdk::{
    yellowstone_grpc_proto::prelude::{
        geyser_client::GeyserClient, subscribe_update::UpdateOneof, SubscribeRequest,
        SubscribeRequestFilterAccounts, SubscribeRequestFilterTransactions, SubscribeUpdate,
    },
    ShredstreamClient,
};
use stream_cases::{
    case::{Case, Service},
    play,
};
use tokio::{net::TcpListener, sync::mpsc, time::timeout};
use tonic::{Code, Status, Streaming};

/// The local server answers at once, so this much silence is an end of the stream.
const SILENCE: Duration = Duration::from_millis(500);

/// Adds the slots of a stream to `seen`. Returns why it ended, or `None` after a silence.
async fn read<T>(
    mut stream: Streaming<T>,
    slot: impl Fn(T) -> Option<u64>,
    seen: &mut Vec<u64>,
) -> Option<Status> {
    loop {
        match timeout(SILENCE, stream.message()).await {
            Err(_) => return None,
            Ok(Ok(None)) => return Some(Status::ok("")),
            Ok(Ok(Some(message))) => seen.extend(slot(message)),
            Ok(Err(status)) => return Some(status),
        }
    }
}

async fn geyser(url: String, case: &Case) -> (Vec<u64>, bool) {
    let mut client = GeyserClient::connect(url).await.unwrap();
    let addresses: Vec<_> = (0..case.addresses).map(|i| format!("{i:044}")).collect();
    let (mut seen, mut missed) = (Vec::new(), false);
    let mut position = None;
    for _ in &case.streams {
        let request = SubscribeRequest {
            from_slot: position,
            accounts: [(
                "accounts".to_owned(),
                SubscribeRequestFilterAccounts {
                    account: addresses.clone(),
                    ..Default::default()
                },
            )]
            .into(),
            transactions: [(
                "transactions".to_owned(),
                SubscribeRequestFilterTransactions::default(),
            )]
            .into(),
            ..Default::default()
        };
        let (requests, receiver) = mpsc::channel(1);
        requests.send(request).await.unwrap();
        let receiver = tokio_stream::wrappers::ReceiverStream::new(receiver);
        let slot = |update: SubscribeUpdate| match update.update_oneof? {
            UpdateOneof::Transaction(transaction) => Some(transaction.slot),
            _ => None,
        };
        let status = match client.subscribe(receiver).await {
            Ok(stream) => read(stream.into_inner(), slot, &mut seen).await,
            Err(status) => Some(status),
        };
        let refused = [Code::OutOfRange, Code::Internal];
        if status.is_some_and(|status| refused.contains(&status.code())) {
            assert!(position.is_some());
            (position, missed) = (None, true);
        } else {
            position = seen.iter().max().copied();
        }
    }
    (seen, missed)
}

async fn shreds(url: String, case: &Case) -> (Vec<u64>, bool) {
    let mut client = ShredstreamClient::connect(url).await.unwrap();
    let mut seen = Vec::new();
    for _ in &case.streams {
        let request = ShredstreamClient::create_empty_entries_request();
        let stream = client.subscribe_entries(request).await.unwrap();
        read(stream, |entry| Some(entry.slot), &mut seen).await;
    }
    (seen, case.streams.len() > 1)
}

#[tokio::test]
async fn a_client_that_follows_the_cases_gets_their_results() {
    let mut played = 0;
    for file in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../cases")).unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let case = Case::read(&path);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(play(case.clone(), listener));
        let (seen, missed) = match case.service {
            Service::Geyser => geyser(url, &case).await,
            Service::Shredstream => shreds(url, &case).await,
        };
        server.abort();

        let name = path.file_stem().unwrap().to_str().unwrap();
        let expected: BTreeSet<_> = (case.result.slots.iter())
            .flat_map(|[first, last]| *first..=*last)
            .collect();
        assert_eq!(
            seen.iter().copied().collect::<BTreeSet<_>>(),
            expected,
            "{name}"
        );
        assert_eq!(missed, case.result.missed, "{name}");
        // The cases about order and repeats do bring slots out of order and more than once.
        assert_eq!(!seen.is_sorted(), name == "geyser-reordered", "{name}");
        assert_eq!(
            seen.len() >= 3 * expected.len(),
            name == "geyser-repeated",
            "{name}"
        );
        played += 1;
    }
    assert_eq!(played, 10);
}
