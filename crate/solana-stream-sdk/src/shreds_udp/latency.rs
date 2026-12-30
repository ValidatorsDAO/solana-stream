use chrono::{DateTime, Utc};
use dashmap::DashMap;
use futures::{stream, StreamExt};
use log::{error, info};
use solana_rpc_client::nonblocking::rpc_client::RpcClient;
use std::{
    collections::{BinaryHeap, HashSet, VecDeque},
    future::Future,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::sync::{Mutex as AsyncMutex, Semaphore};

/// Samples awaiting block time, keyed by slot. SDK-generated samples carry an empty signature.
pub type TransactionsBySlot = Arc<DashMap<u64, Vec<(String, DateTime<Utc>)>>>;

const MAX_PENDING: usize = 128;
const MAX_AGE: chrono::Duration = chrono::Duration::seconds(60);
const POLL_INTERVAL: Duration = Duration::from_millis(420);
const POLL_BATCH: usize = 4;
const RPC_CONCURRENCY: usize = 2;
const CACHE_SLOTS: usize = 20;
const HISTORY: usize = 420;

#[derive(Default)]
struct RecentSlots {
    order: VecDeque<u64>,
    seen: HashSet<u64>,
}

#[derive(Default)]
pub(super) struct SlotSampler {
    pub(super) pending: TransactionsBySlot,
    recent: Mutex<RecentSlots>,
    last_slot: AtomicU64,
}

impl SlotSampler {
    pub(super) fn observe(&self, slot: u64, now: impl FnOnce() -> DateTime<Utc>) {
        // Consecutive shreds from the same slot avoid a clock read and all locks.
        // Slot zero uses the regular path, including the first observation at genesis.
        if slot != 0 && self.last_slot.load(Ordering::Relaxed) == slot {
            return;
        }
        let mut recent = self.recent.lock().unwrap();
        if recent.seen.insert(slot) {
            if recent.order.len() == MAX_PENDING {
                let oldest = recent.order.pop_front().unwrap();
                recent.seen.remove(&oldest);
            }
            recent.order.push_back(slot);
            // Admission is serialized across cloned receiver states. During an outage keep
            // pending observations available for retries until the monitor expires them.
            if self.pending.len() < MAX_PENDING {
                self.pending
                    .entry(slot)
                    .or_insert_with(|| vec![(String::new(), now())]);
            }
        }
        self.last_slot.store(slot, Ordering::Relaxed);
    }
}

type SlotCacheEntry = AsyncMutex<Option<(u64, DateTime<Utc>)>>;

struct BlockTimeLookup {
    rpc: RpcClient,
    slots: [SlotCacheEntry; CACHE_SLOTS],
    requests: Semaphore,
}

/// Small shared block-time cache for the optional UDP monitor.
#[derive(Clone)]
pub struct BlockTimeCache(Arc<BlockTimeLookup>);

impl BlockTimeCache {
    pub fn new(rpc_endpoint: &str) -> Self {
        Self::with_rpc(RpcClient::new(rpc_endpoint.to_owned()))
    }

    fn with_rpc(rpc: RpcClient) -> Self {
        Self(Arc::new(BlockTimeLookup {
            rpc,
            slots: Default::default(),
            requests: Semaphore::new(RPC_CONCURRENCY),
        }))
    }

    async fn get_block_time(&self, slot: u64) -> Option<DateTime<Utc>> {
        // The small cache also serializes lookups for the same key. Cancelling a lookup
        // releases both guards, so a later task can retry it.
        let mut cached = self.0.slots[slot as usize % CACHE_SLOTS].lock().await;
        if let Some((key, time)) = *cached {
            if key == slot {
                return Some(time);
            }
        }
        let _request = self.0.requests.acquire().await.ok()?;
        match self.0.rpc.get_block_time(slot).await {
            Ok(timestamp) => {
                let Some(time) = DateTime::from_timestamp(timestamp, 0) else {
                    error!("Invalid block time for slot {slot}");
                    return None;
                };
                *cached = Some((slot, time));
                Some(time)
            }
            Err(err) => {
                let message = format!("{err:?}");
                if !message.contains("Block not available") {
                    error!(
                        "Error fetching block time for slot {slot}: {}",
                        crate::redact::redact_urls(&message)
                    );
                }
                None
            }
        }
    }
}

#[derive(Default)]
struct Monitor {
    last_polled: Option<u64>,
    latencies: VecDeque<i64>,
    sum_ms: i128,
}

impl Monitor {
    async fn poll<F, Fut>(&mut self, pending: &TransactionsBySlot, now: DateTime<Utc>, lookup: F)
    where
        F: Fn(u64) -> Fut,
        Fut: Future<Output = Option<DateTime<Utc>>>,
    {
        let oldest = now - MAX_AGE;
        pending.retain(|_, samples| {
            samples.retain(|(_, at)| *at >= oldest);
            !samples.is_empty()
        });
        // Select the next four slots after the cursor, wrapping at the end. Failed lookups
        // cannot monopolize the budget. The temporary list also stays bounded when an
        // application writes additional slots directly through the public map.
        let mut next = BinaryHeap::with_capacity(POLL_BATCH + 1);
        for entry in pending.iter() {
            let slot = *entry.key();
            let key = (self.last_polled.is_some_and(|last| slot <= last), slot);
            next.push(key);
            if next.len() > POLL_BATCH {
                next.pop();
            }
        }
        let batch = next.into_sorted_vec();
        if let Some(&(_, last)) = batch.last() {
            self.last_polled = Some(last);
        }
        let mut lookups = stream::iter(batch)
            .map(|(_, slot)| {
                let time = lookup(slot);
                async move { (slot, time.await) }
            })
            .buffer_unordered(RPC_CONCURRENCY);
        while let Some((slot, time)) = lookups.next().await {
            let Some(time) = time else {
                continue;
            };
            let Some((_, samples)) = pending.remove(&slot) else {
                continue;
            };
            for (_, received) in samples {
                let ms = received
                    .signed_duration_since(time)
                    .num_milliseconds()
                    .saturating_sub(500)
                    .max(0);
                if self.latencies.len() == HISTORY {
                    self.sum_ms -= i128::from(self.latencies.pop_front().unwrap());
                }
                self.latencies.push_back(ms);
                self.sum_ms += i128::from(ms);
                info!(
                    "Slot: {slot}\n\
                     ⏰ BlockTime: {}\n\
                     📥 ReceivedAt: {}\n\
                     🚀 Adjusted Latency: {ms} ms\n\
                     📊 Average Latency (latest {}): {:.2} ms\n",
                    time.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                    received.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                    self.latencies.len(),
                    self.sum_ms as f64 / self.latencies.len() as f64,
                );
            }
        }
    }
}

pub async fn latency_monitor_task(cache: BlockTimeCache, pending: TransactionsBySlot) {
    let mut monitor = Monitor::default();
    loop {
        tokio::time::sleep(POLL_INTERVAL).await;
        monitor
            .poll(&pending, Utc::now(), |slot| cache.get_block_time(slot))
            .await;
    }
}

#[cfg(test)]
mod tests;
