//! Single-session Geyser stream loop, event delivery, and status extraction.

use super::{Progress, StreamEvent, Timing, GET_SLOT_TIMEOUT, MAX_UPDATE_BYTES};
use anyhow::Context;
use crate::runtime::resume::ResumePoint;
use futures::{SinkExt, StreamExt};
use log::{info, warn};
use solana_stream_sdk::yellowstone_grpc_proto::geyser::SubscribeRequestPing;
use solana_stream_sdk::{
    tune_geyser_grpc_builder, GeyserGrpcClient, GeyserGrpcClientError, GeyserReconnectConfig,
    GeyserReconnectEvent, GeyserReconnectPolicy, GeyserSubscribeRequest, GeyserUpdateOneof,
};
use tokio::sync::mpsc;
use tokio::time::{timeout, Instant};
use tonic::transport::ClientTlsConfig;
use tonic::Status;

pub(super) async fn stream_once(
    grpc_endpoint: &str,
    x_token: Option<&str>,
    request: &GeyserSubscribeRequest,
    resume_point: &mut ResumePoint,
    events_tx: &mpsc::Sender<StreamEvent>,
    timing: &Timing,
    progress: &mut Progress,
) -> anyhow::Result<()> {
    let idle_timeout = timing.idle_timeout;
    let mut builder = tune_geyser_grpc_builder(GeyserGrpcClient::build_from_shared(
        grpc_endpoint.to_string(),
    )?)
    .max_decoding_message_size(MAX_UPDATE_BYTES)
    .set_reconnect_config(
        GeyserReconnectConfig::default()
            .with_backoff(timing.reconnect_backoff.clone())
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

    if resume_point.from_slot().is_some() {
        request.from_slot = resume_point.from_slot();
    } else if request.from_slot.is_none() {
        // A drop before the first update would leave no position. The server knows one; some
        // servers do not answer this.
        let commitment = request.commitment.and_then(|c| c.try_into().ok());

        if let Ok(Ok(answer)) = timeout(GET_SLOT_TIMEOUT, client.get_slot(commitment)).await {
            progress.start_slot = Some(answer.slot);
        }
    }

    let (mut sink, mut stream) =
        timeout(idle_timeout, client.subscribe_with_reconnect(Some(request)))
            .await
            .context("subscribing took too long")??;
    progress.opened = true;

    while let Some(event) = timeout(idle_timeout, stream.next())
        .await
        .with_context(|| format!("nothing received for {idle_timeout:?}, not even a ping"))?
    {
        let event = event?;
        let now = Instant::now();
        resume_point.on_message(now);

        if matches!(event, GeyserReconnectEvent::Update(_)) {
            if !progress.started {
                progress.start(resume_point);
            }

            // Told now, not at the drop: what the receiver loads must not end before the
            // stream begins.
            if let Some(lost) = resume_point.take_lost_updates() {
                let replay_from_slot = lost.replay_from_slot;
                send_event(events_tx, StreamEvent::UpdatesLost { replay_from_slot }).await?;
            }
        }

        match event {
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
                    resume_point.on_update(&update, now);
                    progress.saw_updates = true;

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
                let replay_from_slot = disconnected.replay_from_slot;
                resume_point.on_disconnected(replay_from_slot);
                send_event(events_tx, StreamEvent::Disconnected(disconnected)).await?;

                // Within seconds of the start the stream has no position of its own.
                if replay_from_slot.is_none() {
                    resume_point.on_skipped();
                }
            }
        }
    }
    Ok(())
}

/// Waits for room when `events_tx` is full, so the event is never dropped.
pub(super) async fn send_event(
    events_tx: &mpsc::Sender<StreamEvent>,
    event: StreamEvent,
) -> anyhow::Result<()> {
    events_tx
        .send(event)
        .await
        .map_err(|_| anyhow::anyhow!("the update receiver was dropped"))
}

/// The server's status in `error`.
pub(super) fn status_of(error: &anyhow::Error) -> Option<&Status> {
    error.chain().find_map(|cause| {
        cause.downcast_ref::<Status>().or_else(|| {
            match cause.downcast_ref::<GeyserGrpcClientError>() {
                Some(GeyserGrpcClientError::TonicStatus(status)) => Some(status),
                _ => None,
            }
        })
    })
}
