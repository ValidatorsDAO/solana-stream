//! The data shreds of one slot.

use super::{
    fec_batch::{FecCommitment, ObservedFec},
    metrics::ShredMetrics,
};
use crate::shred::Shred;
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub(super) struct SlotKey {
    pub(super) slot: u64,
    pub(super) version: u16,
}

#[derive(Clone, Default)]
pub(super) struct SlotDataBatch {
    pub(super) observed: BTreeMap<u32, ObservedFec>,
    pub(super) data_shreds: BTreeMap<u32, Shred>,
    pub(super) data_complete_indices: BTreeSet<u32>,
    pub(super) boundary: Option<u32>,
}

impl SlotDataBatch {
    #[cfg(test)]
    pub(super) fn insert_data_shred(
        &mut self,
        shred: Shred,
        metrics: &ShredMetrics,
    ) -> Option<Vec<Shred>> {
        self.store_data_shred(shred, metrics, None, false);
        self.ready_segment()
    }

    pub(super) fn store_data_shred(
        &mut self,
        shred: Shred,
        metrics: &ShredMetrics,
        commitment: Option<&FecCommitment>,
        rebuilt: bool,
    ) {
        let index = shred.index();
        if self.boundary.is_some_and(|done| index <= done) {
            return;
        }
        if let Some(id) = commitment {
            // Keep the commitment and layout with every retained slot fragment.
            // The independently bounded FEC diagnostics table may evict first.
            let observed = self
                .observed
                .entry(shred.fec_set_index())
                .or_insert_with(|| ObservedFec {
                    commitment: id.clone(),
                    data: Default::default(),
                });
            if !observed.accepts(id, &shred) {
                metrics.inc_fec_mismatch();
                return;
            }
        }
        if let Some(existing) = self.data_shreds.get(&index) {
            if existing.payload() != shred.payload() {
                metrics.inc_duplicate_conflict();
                // A fully checked rebuild is authoritative for the FEC; never
                // mix its data with stale unchecked pieces at the same indices.
                if !rebuilt {
                    return;
                }
            } else {
                return;
            }
        }
        if shred.data_complete() {
            self.data_complete_indices.insert(index);
        } else if rebuilt {
            self.data_complete_indices.remove(&index);
        }
        self.data_shreds.insert(index, shred);
    }

    pub(super) fn ready_segment(&mut self) -> Option<Vec<Shred>> {
        let base = self.boundary.map_or(0, |index| index.saturating_add(1));
        let mut start = base;

        for &complete in self.data_complete_indices.range(base..) {
            // BTreeMap keys are unique. This range is contiguous exactly when
            // it contains as many keys as there are possible indices.
            let expected = (complete - start) as usize + 1;
            if self.data_shreds.len() >= expected
                && self.data_shreds.range(start..=complete).count() == expected
            {
                let mut selected = self.data_shreds.split_off(&start);
                self.data_shreds = selected.split_off(&(complete + 1));
                self.data_complete_indices = self.data_complete_indices.split_off(&(complete + 1));
                self.observed = self.observed.split_off(&(complete + 1));
                self.boundary = Some(complete);
                return Some(selected.into_values().collect());
            }
            start = complete + 1;
        }
        // A later end marker alone is insufficient reason to discard a gap:
        // reordered data or parity can still unlock both segments.
        None
    }
}

pub(super) fn missing_ranges(
    fec_set: u32,
    required: Option<usize>,
    data_shreds: &HashMap<u32, Shred>,
) -> Vec<(u32, u32)> {
    let Some(req) = required else {
        return Vec::new();
    };
    let mut ranges = Vec::new();
    let mut start: Option<u32> = None;
    let mut last_missing: Option<u32> = None;
    for idx in fec_set..(fec_set + req as u32) {
        if data_shreds.contains_key(&idx) {
            if let (Some(s), Some(e)) = (start.take(), last_missing.take()) {
                ranges.push((s, e));
                if ranges.len() >= 6 {
                    return ranges;
                }
            }
        } else {
            if start.is_none() {
                start = Some(idx);
            }
            last_missing = Some(idx);
        }
    }
    if let (Some(s), Some(e)) = (start, last_missing) {
        ranges.push((s, e));
    }
    ranges
}
