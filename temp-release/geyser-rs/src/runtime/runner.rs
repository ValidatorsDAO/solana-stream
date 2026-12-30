//! The Geyser stream runner.
//!
//! It subscribes with `subscribe_with_reconnect` (yellowstone-grpc-client 17), the
//! recommended path: the stream reconnects by itself, replays from the last confirmed slot
//! and reports each dropped connection as `ReconnectEvent::Disconnected`, listing the banks
//! it delivered only in part. When the stream gives up (its retry budget is spent) or falls
//! silent, the runner subscribes again with `from_slot`. When the server no longer has that
//! slot, it continues from the oldest one the server has, or at the live tip, and tells the
//! receiver.
use crate::runtime::resume::{RefusedPosition, ResumePoint};
use log::{error, warn};
use solana_stream_sdk::{
    GeyserBackoff, GeyserDisconnected, GeyserSubscribeRequest, GeyserSubscribeUpdate,
};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::{error::Elapsed, Instant};
use tonic::Code;

/// Reconnects the stream makes by itself before it ends with the last error: after 100 ms,
/// 200 ms, … 3.2 s, about 6 s in all. A connection that delivers a block refills it.
pub const RECONNECT_BACKOFF: GeyserBackoff = GeyserBackoff::new(Duration::from_millis(100), 2.0, 6);

/// Delay before the runner subscribes again after the stream gave up; it doubles up to
/// [`RESUBSCRIBE_MAX_DELAY`] and starts over once a stream delivered updates.
const RESUBSCRIBE_DELAY: Duration = Duration::from_secs(1);
const RESUBSCRIBE_MAX_DELAY: Duration = Duration::from_secs(60);

/// Subscribe again when nothing arrived for this long. A connection can stop delivering
/// without an error (a NAT entry expired, a host went away). Yellowstone gRPC servers ping
/// every 10 s, so a longer silence means the connection is gone, however rarely the filters
/// match. Keep it well below the window a server replays (150 slots by default, about 60 s).
mod stream;

use stream::{send_event, status_of, stream_once};

const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// Some servers do not answer `GetSlot`, and the stream should not wait for it.
pub(super) const GET_SLOT_TIMEOUT: Duration = Duration::from_secs(3);

/// A server can count a connection that went silent until it notices, too.
const SILENT_CONNECTION_COUNTS: Duration = Duration::from_secs(120);

/// The largest update to accept. tonic stops at 4 MiB, and a full block can be larger.
pub(super) const MAX_UPDATE_BYTES: usize = 64 * 1024 * 1024;

/// What the runner hands to the receiver.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub enum StreamEvent {
    Update(GeyserSubscribeUpdate),
    /// The connection dropped and the runner is reconnecting. Drop what you derived from
    /// `partial_banks`; the replay from `replay_from_slot` resends the ones at or above it
    /// whole.
    Disconnected(GeyserDisconnected),
    /// The server no longer has the slot to resume from, or the stream dropped before it had
    /// one, so updates may be missing and nothing resends them. Sent when the stream
    /// continues: from `replay_from_slot`, or at the live tip without one. Load the current
    /// state (over RPC, for example), and keep what you load when a replayed update carries an
    /// older slot.
    UpdatesLost {
        #[allow(dead_code)]
        replay_from_slot: Option<u64>,
    },
}

/// Streams events into `events_tx` until the server rejects the subscription in a way no
/// reconnect can fix; the error carries the server's message. Yellowstone gRPC 17 ends a
/// `Subscribe` stream whose request is larger than the server's `max_decoding_message_size`
/// with `RESOURCE_EXHAUSTED`. The reconnecting stream retries it within its budget (it also
/// treats the status as transient) and then ends with it; subscribing again would get the same
/// answer.
///
/// Updates are dropped with a warning when `events_tx` is full. The other events are never
/// dropped.
pub async fn run_geyser_stream(
    grpc_endpoint: String,
    x_token: Option<String>,
    request: GeyserSubscribeRequest,
    events_tx: mpsc::Sender<StreamEvent>,
) -> anyhow::Result<()> {
    let timing = Timing {
        reconnect_backoff: RECONNECT_BACKOFF,
        idle_timeout: IDLE_TIMEOUT,
        resubscribe_delay: RESUBSCRIBE_DELAY,
    };
    run_with_timing(grpc_endpoint, x_token, request, events_tx, timing).await
}

/// The waits that the tests shorten.
pub(super) struct Timing {
    reconnect_backoff: GeyserBackoff,
    pub(super) idle_timeout: Duration,
    resubscribe_delay: Duration,
}

pub(super) async fn run_with_timing(
    grpc_endpoint: String,
    x_token: Option<String>,
    mut request: GeyserSubscribeRequest,
    events_tx: mpsc::Sender<StreamEvent>,
    timing: Timing,
) -> anyhow::Result<()> {
    let mut delay = timing.resubscribe_delay;
    let mut resume_point = ResumePoint::new(request.commitment);
    let mut silent_connection_until = Instant::now();
    loop {
        let mut progress = Progress::default();
        let error = match stream_once(
            &grpc_endpoint,
            x_token.as_deref(),
            &request,
            &mut resume_point,
            &events_tx,
            &timing,
            &mut progress,
        )
        .await
        {
            Ok(()) => anyhow::anyhow!("the server ended the stream"),
            Err(error) => error,
        };

        let now = Instant::now();
        if progress.saw_updates {
            delay = timing.resubscribe_delay;
            silent_connection_until = now;
        }
        // Right after a silence, a limit on streams can still count the old connection. The
        // time starts when the server answers again.
        let exhausted = status_of(&error).filter(|s| s.code() == Code::ResourceExhausted);
        if error.is::<Elapsed>() || (exhausted.is_none() && now < silent_connection_until) {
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
        if events_tx.is_closed() {
            return Err(anyhow::anyhow!("the update receiver was dropped"));
        }

        let silent = error.is::<Elapsed>();
        if progress.opened && silent && !progress.started {
            progress.start(&mut resume_point);
        }
        let had_position = resume_point.from_slot().is_some() || request.from_slot.is_some();
        let lost = status_of(&error)
            .filter(|_| had_position)
            .and_then(RefusedPosition::from_status);
        if let Some(lost) = &lost {
            resume_point.on_lost(lost.oldest_slot, now);
            request.from_slot = None;
            delay = timing.resubscribe_delay;
            warn!(
                "The server does not replay from the slot to resume from ({error:#}). \
                 Continuing from slot {:?}: updates may be missing.",
                resume_point.from_slot()
            );
        } else {
            error!("Geyser stream failed: {error:#}");
        }
        let replay_from_slot = resume_point.from_slot();
        // A stream dropped, and nobody knows where it was.
        if progress.started && !had_position {
            resume_point.on_skipped();
        }
        // The stream did not report this drop itself (it fell silent, or gave up).
        let partial_banks = resume_point.take_partial_banks();
        if !partial_banks.is_empty() {
            send_event(
                &events_tx,
                StreamEvent::Disconnected(GeyserDisconnected {
                    partial_banks,
                    replay_from_slot,
                }),
            )
            .await?;
        }

        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(RESUBSCRIBE_MAX_DELAY);
    }
}

#[derive(Default)]
pub(super) struct Progress {
    opened: bool,
    /// The server sent something. Yellowstone pings at once.
    started: bool,
    /// The slot the server reported before a stream without a position.
    start_slot: Option<u64>,
    saw_updates: bool,
}

impl Progress {
    pub(super) fn start(&mut self, resume_point: &mut ResumePoint) {
        self.started = true;
        if let Some(slot) = self.start_slot.take() {
            resume_point.on_start(slot);
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[cfg(test)]
mod tests_mock;
#[cfg(test)]
mod tests_reconnect;
#[cfg(test)]
mod tests_resume;
