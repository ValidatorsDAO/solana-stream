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

    loop {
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
        if tracked_slot.load(Ordering::Relaxed) > slot_before {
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
        if had_position && status.is_some_and(refuses_position) {
            warn!(
                "The server does not replay from the slot to resume from ({e:#}). Continuing \
                 at the live tip: the updates in between are lost."
            );
            tracked_slot.store(0, Ordering::Relaxed);
            reconnect_backoff.reset();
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
mod tests;
