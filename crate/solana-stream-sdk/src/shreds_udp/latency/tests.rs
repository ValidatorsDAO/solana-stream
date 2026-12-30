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
