//! Keeps a Shreds subscription open.
use futures::StreamExt;
use log::{error, info};
use solana_stream_sdk::shredstream_proto::Entry;
use solana_stream_sdk::{ShredstreamClient, SubscribeEntriesRequest};
use std::future::Future;
use std::time::{Duration, Instant};
use tokio::time::{sleep, timeout};

/// Shreds never pause for long, so a longer silence means that the connection is gone. Raise
/// it if you use filters that match rarely.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// Delay before a new subscription. It doubles up to the maximum, and starts over once a
/// stream stayed open for longer than that.
const RETRY_MIN: Duration = Duration::from_millis(200);
const RETRY_MAX: Duration = Duration::from_secs(10);

/// Hands every entry to `on_entry`. Subscribes again when the stream ends, fails, falls
/// silent or cannot be opened, so it never returns. Shreds are not replayed: what was sent
/// in between is lost.
pub async fn run_shreds_stream<F, Fut>(
    endpoint: &str,
    request: SubscribeEntriesRequest,
    idle_timeout: Duration,
    mut on_entry: F,
) where
    F: FnMut(Entry) -> Fut,
    Fut: Future<Output = ()>,
{
    let mut delay = RETRY_MIN;
    loop {
        let started = Instant::now();
        let reason = match stream_once(endpoint, &request, idle_timeout, &mut on_entry).await {
            Ok(()) => "the server ended the stream".to_string(),
            Err(error) => describe(error.as_ref()),
        };
        if started.elapsed() > RETRY_MAX {
            delay = RETRY_MIN;
        }
        error!("Shreds stream stopped: {reason}. Subscribing again in {delay:?}");
        sleep(delay).await;
        delay = (delay * 2).min(RETRY_MAX);
    }
}

/// The error with its causes: "transport error" alone does not say what went wrong.
fn describe(error: &(dyn std::error::Error + 'static)) -> String {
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

async fn stream_once<F, Fut>(
    endpoint: &str,
    request: &SubscribeEntriesRequest,
    idle_timeout: Duration,
    on_entry: &mut F,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>>
where
    F: FnMut(Entry) -> Fut,
    Fut: Future<Output = ()>,
{
    let silent = |_| format!("nothing received for {idle_timeout:?}");
    let mut client = timeout(idle_timeout, ShredstreamClient::connect(endpoint))
        .await
        .map_err(silent)??;
    let mut stream = timeout(idle_timeout, client.subscribe_entries(request.clone()))
        .await
        .map_err(silent)??;
    info!("Shreds stream open");
    while let Some(entry) = timeout(idle_timeout, stream.next()).await.map_err(silent)? {
        on_entry(entry?).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::run_shreds_stream;
    use futures::stream::{self, BoxStream, StreamExt};
    use solana_stream_sdk::shredstream_proto::shredstream_proxy_server::{
        ShredstreamProxy, ShredstreamProxyServer,
    };
    use solana_stream_sdk::shredstream_proto::{Entry, SubscribeEntriesRequest};
    use solana_stream_sdk::ShredstreamClient;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;
    use tokio::sync::mpsc;
    use tonic::transport::{server::TcpIncoming, Server};
    use tonic::{Request, Response, Status};

    /// Sends one entry per subscription, with its number as the slot. Then the first stream
    /// ends, the second fails, and the others fall silent.
    struct MockProxy(AtomicU64);

    #[tonic::async_trait]
    impl ShredstreamProxy for MockProxy {
        type SubscribeEntriesStream = BoxStream<'static, Result<Entry, Status>>;

        async fn subscribe_entries(
            &self,
            _request: Request<SubscribeEntriesRequest>,
        ) -> Result<Response<Self::SubscribeEntriesStream>, Status> {
            let slot = self.0.fetch_add(1, Ordering::SeqCst) + 1;
            let entry = stream::iter([Ok(Entry {
                slot,
                ..Default::default()
            })]);
            Ok(Response::new(match slot {
                1 => entry.boxed(),
                2 => entry
                    .chain(stream::iter([Err(Status::unavailable("going away"))]))
                    .boxed(),
                _ => entry.chain(stream::pending()).boxed(),
            }))
        }
    }

    #[tokio::test]
    async fn subscribes_again_after_an_end_an_error_and_a_silence() {
        let incoming = TcpIncoming::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let endpoint = format!("http://{}", incoming.local_addr().unwrap());
        tokio::spawn(
            Server::builder()
                .add_service(ShredstreamProxyServer::new(MockProxy(AtomicU64::new(0))))
                .serve_with_incoming(incoming),
        );
        let (slots_tx, mut slots_rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let request = ShredstreamClient::create_empty_entries_request();
            run_shreds_stream(&endpoint, request, Duration::from_millis(300), |entry| {
                let slots_tx = slots_tx.clone();
                async move { slots_tx.send(entry.slot).unwrap() }
            })
            .await;
        });

        let mut slots = Vec::new();
        while slots.len() < 4 {
            match tokio::time::timeout(Duration::from_secs(5), slots_rx.recv()).await {
                Ok(Some(slot)) => slots.push(slot),
                _ => break,
            }
        }
        assert_eq!(slots, [1, 2, 3, 4]);
    }
}
