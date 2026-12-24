//! Bounds on what waits in memory.

use super::{
    fec_batch::{FecKey, ShredBatch},
    slot_batch::SlotDataBatch,
};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    time::{Duration, Instant},
};

// Keep two payload references while a segment is in flight (one per FEC
// and one per slot). Both tables also cap keys for mostly-empty inputs.
pub(super) const MAX_RESIDENT_SHREDS: usize = 65_536;
pub(super) const MAX_IN_FLIGHT_FEC: usize = 2048;
pub(super) const MAX_IN_FLIGHT_SLOT_VERSIONS: usize = 256;
pub(super) const MAX_RECENT_FEC: usize = 131_072;

pub(super) struct ShredBuffers<K, V> {
    pub(super) entries: BTreeMap<K, V>,
    pub(super) resident: usize,
}

impl<K: Ord, V> Default for ShredBuffers<K, V> {
    fn default() -> Self {
        Self {
            entries: BTreeMap::new(),
            resident: 0,
        }
    }
}

pub(super) trait BufferedShreds {
    fn buffered(&self) -> usize;
}

impl BufferedShreds for ShredBatch {
    fn buffered(&self) -> usize {
        self.data_shreds.len() + self.code_shreds.len()
    }
}

impl BufferedShreds for SlotDataBatch {
    fn buffered(&self) -> usize {
        self.data_shreds.len()
    }
}

impl<K: Ord + Copy, V: BufferedShreds + Default> ShredBuffers<K, V> {
    pub(super) fn update<R>(
        &mut self,
        key: K,
        max_keys: usize,
        expired: impl Fn(&K) -> bool,
        f: impl FnOnce(&mut V) -> R,
    ) -> R {
        while let Some((oldest, _)) = self.entries.first_key_value() {
            if !expired(oldest)
                && self.resident < MAX_RESIDENT_SHREDS
                && (self.entries.len() < max_keys || self.entries.contains_key(&key))
            {
                break;
            }
            let (_, batch) = self.entries.pop_first().expect("non-empty");
            self.resident -= batch.buffered();
        }
        let batch = self.entries.entry(key).or_default();
        self.resident -= batch.buffered();
        let result = f(batch);
        self.resident += batch.buffered();
        result
    }
}

#[derive(Default)]
pub(super) struct RecentFecs {
    pub(super) require_code_match: Option<bool>,
    pub(super) completed: TimedFecs,
    pub(super) suppressed: TimedFecs,
}

#[derive(Default)]
pub(super) struct TimedFecs {
    pub(super) entries: HashMap<FecKey, Instant>,
    pub(super) order: VecDeque<(FecKey, Instant)>,
}

impl TimedFecs {
    pub(super) fn contains(&self, key: &FecKey, now: Instant, ttl: Duration) -> bool {
        self.entries
            .get(key)
            .is_some_and(|at| now.saturating_duration_since(*at) < ttl)
    }
    pub(super) fn mark(&mut self, key: FecKey, now: Instant, ttl: Duration) {
        while let Some(&(old, at)) = self.order.front() {
            if self.order.len() < MAX_RECENT_FEC && now.saturating_duration_since(at) < ttl {
                break;
            }
            self.order.pop_front();
            if self.entries.get(&old) == Some(&at) {
                self.entries.remove(&old);
            }
        }
        self.entries.insert(key, now);
        self.order.push_back((key, now));
    }
}
