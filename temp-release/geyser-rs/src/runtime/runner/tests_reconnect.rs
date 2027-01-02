//! Runner tests covering idle silence replacement, mid-bank drops, and reconnect timing.

use super::tests_mock::{account, dropped, run_until, serve, timing, update, UpdateStream};
use super::{run_with_timing, StreamEvent};
use futures::stream;
use futures::StreamExt;
use solana_stream_sdk::yellowstone_grpc_proto::geyser::subscribe_update::UpdateOneof;
use solana_stream_sdk::yellowstone_grpc_proto::geyser::{
    SlotStatus, SubscribeRequest, SubscribeUpdate, SubscribeUpdateAccount,
    SubscribeUpdateAccountInfo, SubscribeUpdatePing, SubscribeUpdateSlot,
};
use solana_stream_sdk::{GeyserBankRef, GEYSER_RECONNECT_FILTER_KEY};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tonic::{Status, Streaming};

#[tokio::test]
async fn a_stream_that_falls_silent_is_replaced_and_pings_alone_keep_it() {
    let started = tokio::time::Instant::now();
    let (from_slots, events) = run_until(
        3,
        0,
        Duration::from_millis(400),
        Default::default(),
        None,
        |call| match call {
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
        },
    )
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

    // 750 ms of pings, then 400 ms of silence.
    let elapsed = started.elapsed();

    assert!(
        elapsed >= Duration::from_millis(1100),
        "replaced after {elapsed:?}"
    );
}

#[tokio::test]
async fn a_new_subscription_replays_from_the_slot_the_stream_named() {
    // Filters that match rarely: the last update is long gone, the chain is at 5000.
    let (from_slots, _) = run_until(
        3,
        1,
        super::IDLE_TIMEOUT,
        Default::default(),
        None,
        |call| match call {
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
        },
    )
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
    let (endpoint, _subscribe_calls, server) = serve(Arc::new(drop_mid_bank), None).await;
    let request = SubscribeRequest {
        accounts: [("accounts".to_string(), Default::default())].into(),
        ..Default::default()
    };
    let (events_tx, mut events_rx) = mpsc::channel(8);
    let runner = tokio::spawn(run_with_timing(
        endpoint,
        None,
        request,
        events_tx,
        timing(2, super::IDLE_TIMEOUT),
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
        let (endpoint, _calls, server) = serve(Arc::new(drop_after_one_slot), None).await;
        let request = SubscribeRequest {
            slots: [("slots".to_string(), Default::default())].into(),
            ..Default::default()
        };
        let (events_tx, mut events_rx) = mpsc::channel(8);
        let runner = tokio::spawn(super::run_geyser_stream(endpoint, None, request, events_tx));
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
