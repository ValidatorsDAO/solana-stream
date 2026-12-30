//! Runner tests covering `RESOURCE_EXHAUSTED` and resume-position loss.

use super::tests_mock::{
    account, describe, dropped, ping, refuse, reject_with_resource_exhausted, run_until, serve,
    timing, update, UpdateStream, SERVER_MESSAGE,
};
use super::run_with_timing;
use futures::stream;
use futures::StreamExt;
use solana_stream_sdk::yellowstone_grpc_proto::geyser::subscribe_update::UpdateOneof;
use solana_stream_sdk::yellowstone_grpc_proto::geyser::{
    SubscribeRequest, SubscribeUpdatePing, SubscribeUpdateSlot,
};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tonic::Status;

#[tokio::test]
async fn resource_exhausted_stops_the_runner_with_the_server_message() {
    let (endpoint, subscribe_calls, server) =
        serve(Arc::new(reject_with_resource_exhausted), None).await;

    // The stream reconnects twice by itself before it ends with the status.
    const RETRIES: u32 = 2;
    let (events_tx, _events_rx) = mpsc::channel(8);
    let request = SubscribeRequest {
        slots: [("slots".to_string(), Default::default())].into(),
        ..Default::default()
    };
    let runner = tokio::spawn(run_with_timing(
        endpoint,
        None,
        request,
        events_tx,
        timing(RETRIES, super::IDLE_TIMEOUT),
    ));

    // A runner that subscribes again does so 10 ms after the stream gave up.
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

#[tokio::test]
async fn a_lost_position_moves_to_the_oldest_slot_and_the_receiver_is_told() {
    // The request's own from_slot is for the first subscription only.
    let request = SubscribeRequest {
        from_slot: Some(100),
        ..Default::default()
    };
    let oldest = |call| -> UpdateStream {
        match call {
            0 => Box::pin(stream::iter([account(500), dropped()])),
            1 => refuse(499, 700),
            _ => Box::pin(stream::iter([account(900)]).chain(stream::pending())),
        }
    };
    let (from_slots, events) =
        run_until(3, 0, super::IDLE_TIMEOUT, request.clone(), None, oldest).await;
    assert_eq!(from_slots, [Some(100), Some(499), Some(710)]);
    // Told when the stream continues, so that what the receiver loads reaches into it.
    assert_eq!(
        events,
        [
            "update 500",
            "disconnected [(500, 7)] Some(499)",
            "lost Some(710)",
            "update 900"
        ]
    );

    // The server moved on in the meantime: do not chase it.
    let tip = |call| -> UpdateStream {
        match call {
            0 => Box::pin(stream::iter([account(500), dropped()])),
            1 => refuse(499, 700),
            2 => refuse(710, 720),
            _ => Box::pin(stream::iter([account(900)]).chain(stream::pending())),
        }
    };
    let (from_slots, events) = run_until(4, 0, super::IDLE_TIMEOUT, request, None, tip).await;
    assert_eq!(from_slots, [Some(100), Some(499), Some(710), None]);
    assert_eq!(events[2..], ["lost None", "update 900"]);
}

#[tokio::test]
async fn a_drop_before_the_first_update_resumes_from_where_the_chain_was_or_is_told() {
    let drop_first = |call| -> UpdateStream {
        match call {
            0 => Box::pin(stream::iter([ping(), dropped()])),
            _ => Box::pin(stream::iter([ping()]).chain(stream::pending())),
        }
    };
    let (from_slots, events) = run_until(
        2,
        0,
        super::IDLE_TIMEOUT,
        Default::default(),
        Some(1000),
        drop_first,
    )
    .await;
    assert_eq!(from_slots, [None, Some(1000)]);
    assert!(events.is_empty(), "{events:?}");

    let (from_slots, events) = run_until(
        2,
        0,
        super::IDLE_TIMEOUT,
        Default::default(),
        None,
        drop_first,
    )
    .await;
    assert_eq!(from_slots, [None, None]);
    assert_eq!(events, ["lost None"]);

    // The stream reconnects by itself, at the tip.
    let (_, events) = run_until(
        2,
        1,
        super::IDLE_TIMEOUT,
        Default::default(),
        Some(1000),
        drop_first,
    )
    .await;
    assert_eq!(events, ["disconnected [] None", "lost None"]);
}

#[tokio::test]
async fn a_stream_that_never_says_anything_resumes_from_where_the_chain_was() {
    let (from_slots, _) = run_until(
        2,
        0,
        Duration::from_millis(100),
        Default::default(),
        Some(1000),
        |_| Box::pin(stream::pending()),
    )
    .await;
    assert_eq!(from_slots, [None, Some(1000)]);
}

#[tokio::test]
async fn at_confirmed_a_processed_slot_does_not_move_the_position() {
    let request = SubscribeRequest {
        commitment: Some(1),
        ..Default::default()
    };
    let slot_then_drop = |call| -> UpdateStream {
        let slot = SubscribeUpdateSlot {
            slot: 2000,
            ..Default::default()
        };
        match call {
            0 => Box::pin(stream::iter([
                update("slots", UpdateOneof::Slot(slot)),
                dropped(),
            ])),
            _ => Box::pin(stream::pending()),
        }
    };
    let (from_slots, _) = run_until(
        2,
        0,
        super::IDLE_TIMEOUT,
        request,
        Some(1000),
        slot_then_drop,
    )
    .await;
    assert_eq!(from_slots, [None, Some(1000)]);
}

#[tokio::test]
async fn a_silence_long_after_an_update_does_not_report_its_bank() {
    let (_, events) = run_until(
        2,
        0,
        Duration::from_millis(400),
        Default::default(),
        None,
        |call| match call {
            0 => {
                let pings = stream::iter(0..36).then(|_| async {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    update("", UpdateOneof::Ping(SubscribeUpdatePing {}))
                });
                Box::pin(
                    stream::iter([account(500)])
                        .chain(pings)
                        .chain(stream::pending()),
                )
            }
            _ => Box::pin(stream::pending()),
        },
    )
    .await;
    assert_eq!(events, ["update 500"]);
}

#[tokio::test]
async fn an_update_over_the_size_limit_does_not_give_up_the_position() {
    let (from_slots, _) = run_until(
        2,
        0,
        super::IDLE_TIMEOUT,
        Default::default(),
        None,
        |call| match call {
            0 => Box::pin(stream::iter([
                account(500),
                Err(Status::out_of_range(
                    "Error, decoded message length too large: found 5 bytes, the limit is: 4 bytes",
                )),
            ])),
            _ => Box::pin(stream::pending()),
        },
    )
    .await;
    assert_eq!(from_slots, [None, Some(499)]);
}
