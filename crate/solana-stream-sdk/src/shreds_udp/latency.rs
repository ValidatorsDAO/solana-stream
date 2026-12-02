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

struct BlockTimeLookup {
    rpc: RpcClient,
    slots: [AsyncMutex<Option<(u64, DateTime<Utc>)>>; CACHE_SLOTS],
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
                    "Slot: {slot}\n⏰ BlockTime: {}\n📥 ReceivedAt: {}\n🚀 Adjusted Latency: {ms} ms\n📊 Average Latency (latest {}): {:.2} ms\n",
                    time.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                    received.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                    self.latencies.len(), self.sum_ms as f64 / self.latencies.len() as f64,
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
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn received() -> DateTime<Utc> {
        DateTime::from_timestamp(1_000, 900_000_000).unwrap()
    }

    #[test]
    fn interleaved_shreds_sample_each_slot_once_even_after_delivery() {
        let sampler = SlotSampler::default();
        let clock_reads = Cell::new(0);
        for sequence in 0..65_536u64 {
            sampler.observe(sequence % 8, || {
                clock_reads.set(clock_reads.get() + 1);
                received()
            });
        }
        let count = sampler.pending.iter().map(|slot| slot.len()).sum::<usize>();
        assert_eq!((clock_reads.get(), count), (8, 8));
        assert!(sampler.pending.iter().all(|slot| slot[0].0.capacity() == 0));
        sampler.pending.remove(&5);
        sampler.observe(5, || panic!("duplicate slot after the monitor consumed it"));
        assert!(!sampler.pending.contains_key(&5));
    }

    #[tokio::test]
    async fn block_time_cache_retries_failures_and_reuses_success_across_clones() {
        use solana_rpc_client::api::request::RpcRequest::GetBlockTime;

        let mocks = [
            (GetBlockTime, Default::default()),
            (GetBlockTime, i64::MAX.into()),
            (GetBlockTime, 1_000_i64.into()),
            (GetBlockTime, 1_001_i64.into()),
        ]
        .into_iter()
        .collect();
        let cache = BlockTimeCache::with_rpc(RpcClient::new_mock_with_mocks_map("succeeds", mocks));
        assert_eq!(cache.get_block_time(42).await, None);
        assert_eq!(cache.get_block_time(42).await, None);
        let another = cache.clone();
        let times = tokio::join!(cache.get_block_time(42), another.get_block_time(42));
        let first = DateTime::from_timestamp(1_000, 0);
        assert_eq!(times, (first, first));
        assert_eq!(
            cache.get_block_time(43).await,
            DateTime::from_timestamp(1_001, 0)
        );
    }

    #[tokio::test]
    async fn outage_caps_pending_slots_and_expired_observations_leave_without_rpc() {
        let sampler = SlotSampler::default();
        for slot in 0..2_000 {
            sampler.observe(slot, received);
        }
        assert_eq!(sampler.pending.len(), MAX_PENDING);
        assert_eq!(sampler.recent.lock().unwrap().order.len(), MAX_PENDING);
        let mut monitor = Monitor::default();
        monitor
            .poll(&sampler.pending, received(), |_| async { None })
            .await;
        assert_eq!(sampler.pending.len(), MAX_PENDING);
        monitor
            .poll(
                &sampler.pending,
                received() + MAX_AGE + chrono::Duration::seconds(1),
                |_| async { panic!("expired observations must not consume the RPC budget") },
            )
            .await;
        assert!(sampler.pending.is_empty());
        sampler.observe(2_000, received);
        assert_eq!(sampler.pending.len(), 1);
    }

    #[tokio::test]
    async fn polling_rotates_past_failures_and_limits_concurrent_lookups() {
        let sampler = SlotSampler::default();
        for slot in 0..(2 * POLL_BATCH) as u64 {
            sampler.observe(slot, received);
        }
        let mut monitor = Monitor::default();
        let calls = RefCell::new(Vec::new());
        let active = Cell::new(0);
        let peak = Cell::new(0);
        for round in 0..3 {
            monitor
                .poll(&sampler.pending, received(), |slot| {
                    let calls = &calls;
                    let active = &active;
                    let peak = &peak;
                    async move {
                        calls.borrow_mut().push(slot);
                        active.set(active.get() + 1);
                        peak.set(peak.get().max(active.get()));
                        tokio::task::yield_now().await;
                        active.set(active.get() - 1);
                        (round > 0).then(|| DateTime::from_timestamp(1_000, 0).unwrap())
                    }
                })
                .await;
            assert_eq!(calls.borrow().len(), (round + 1) * POLL_BATCH);
        }
        assert_eq!(peak.get(), RPC_CONCURRENCY);
        assert_eq!(*calls.borrow(), [0, 1, 2, 3, 4, 5, 6, 7, 0, 1, 2, 3]);
        assert!(sampler.pending.is_empty());
        assert_eq!(monitor.latencies.len(), 8);
        assert_eq!(monitor.sum_ms, 8 * 400);
    }

    #[tokio::test]
    async fn fresh_caller_samples_survive_retries_and_use_a_bounded_moving_average() {
        let pending: TransactionsBySlot = Default::default();
        let mut records = vec![(
            "expired".to_owned(),
            received() - MAX_AGE - chrono::Duration::seconds(1),
        )];
        records.extend((0..=HISTORY).map(|i| {
            (
                i.to_string(),
                received() + chrono::Duration::milliseconds(i as i64),
            )
        }));
        pending.insert(42, records);
        let mut monitor = Monitor::default();
        monitor.poll(&pending, received(), |_| async { None }).await;
        assert_eq!(pending.get(&42).unwrap().len(), HISTORY + 1);
        monitor
            .poll(&pending, received(), |_| async {
                DateTime::from_timestamp(1_000, 0)
            })
            .await;
        assert!(pending.is_empty());
        assert_eq!(monitor.latencies.len(), HISTORY);
        assert_eq!(monitor.latencies.front(), Some(&401));
        assert_eq!(monitor.latencies.back(), Some(&(400 + HISTORY as i64)));
        assert_eq!(monitor.sum_ms, (401..=400 + HISTORY as i128).sum::<i128>());
    }
}
