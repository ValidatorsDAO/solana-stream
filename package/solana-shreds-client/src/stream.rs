//! Shared reconnect backoff, status reporting, and error-chain formatting.

use std::{
    future::Future,
    time::{Duration, Instant},
};

use napi::threadsafe_function::ThreadsafeFunctionCallMode;

use crate::{ShredsStreamStatus, StatusCallback, RETRY_MAX, RETRY_MIN};

/// The error with its causes: "transport error" alone does not say what went wrong.
pub(crate) fn describe(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        let cause_text = cause.to_string();
        if !text.ends_with(&cause_text) {
            text = format!("{text}: {cause_text}");
        }
        source = cause.source();
    }
    text
}

pub(crate) fn notify_status(callback: Option<&StatusCallback>, status: ShredsStreamStatus) {
    if let Some(callback) = callback {
        callback.call(status, ThreadsafeFunctionCallMode::NonBlocking);
    }
}

/// Runs `stream_once` in a reconnect loop with exponential backoff (`RETRY_MIN` .. `RETRY_MAX`).
pub(crate) async fn run_with_reconnect<F, Fut>(
    error_prefix: &str,
    reconnect: bool,
    on_status_callback: Option<&StatusCallback>,
    mut stream_once: F,
) where
    F: FnMut() -> Fut,
    Fut: Future<Output = std::result::Result<(), String>>,
{
    let mut delay = RETRY_MIN;
    loop {
        let started = Instant::now();
        let reason = match stream_once().await {
            Ok(()) => "the server ended the stream".to_string(),
            Err(reason) => reason,
        };
        if started.elapsed() > RETRY_MAX {
            delay = RETRY_MIN;
        }
        if on_status_callback.is_none() {
            eprintln!("{error_prefix}: {reason}");
        }
        notify_status(
            on_status_callback,
            ShredsStreamStatus {
                state: "disconnected".to_string(),
                reason: Some(reason),
                retry_in_ms: reconnect.then_some(delay.as_millis() as u32),
            },
        );
        if !reconnect {
            return;
        }
        napi::tokio::time::sleep(delay).await;
        delay = (delay * 2).min(RETRY_MAX);
    }
}

/// Resolves the idle timeout from optional stream options (default `default_timeout` when watched).
pub(crate) fn resolve_idle_timeout(
    idle_timeout_ms: Option<u32>,
    watched: bool,
    default_timeout: Duration,
) -> Option<Duration> {
    match idle_timeout_ms {
        Some(0) => None,
        Some(ms) => Some(Duration::from_millis(ms.into())),
        None => watched.then_some(default_timeout),
    }
}
