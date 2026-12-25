//! The shreds of one erasure batch.

use super::{
    buffers::BufferedShreds,
    metrics::ShredMetrics,
    prefilter::{CODING_HEADER_LEN, COMMON_HEADER_LEN},
};
use crate::shred::{self, Shred};
use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, OnceLock},
};

#[derive(Clone, PartialEq, Eq)]
pub(super) struct FecCommitment {
    root: solana_hash::Hash,
    chain: solana_hash::Hash,
    resigned: bool,
}

impl FecCommitment {
    pub(super) fn from_shred(shred: &Shred) -> Option<Self> {
        Some(Self {
            root: shred.merkle_root().ok()?,
            chain: shred.chained_merkle_root().ok()?,
            resigned: shred.variant().resigned(),
        })
    }
}

#[derive(Clone)]
pub(super) struct ObservedFec {
    pub(super) commitment: FecCommitment,
    pub(super) data: shred::FecData,
}

impl ObservedFec {
    pub(super) fn accepts(&mut self, commitment: &FecCommitment, shred: &Shred) -> bool {
        if self.commitment != *commitment {
            return false;
        }
        match shred {
            Shred::ShredData(data) => self.data.observe(data).is_ok(),
            Shred::ShredCode(_) => true,
        }
    }
}

#[derive(Clone, Default)]
pub(super) enum Recovery {
    #[default]
    Waiting,
    // A worker records its result outside the shared lock. The ticket stays
    // with its original batch even if the buffer evicts and recreates the key.
    Mixed(Arc<OnceLock<bool>>),
    Finished,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub struct FecKey {
    pub slot: u64,
    pub version: u16,
    pub fec_set: u32,
}

#[derive(Debug)]
pub struct BatchStatus {
    pub data_len: usize,
    pub code_len: usize,
    pub required_data: Option<usize>,
    pub required_data_from_data: Option<usize>,
    pub required_data_from_code: Option<usize>,
    pub data_complete_seen: bool,
    pub missing: Vec<u32>,
    pub missing_ranges: Vec<(u32, u32)>,
    pub dup_data: usize,
    pub dup_code: usize,
    pub expected_first_coding_index: Option<u32>,
    pub expected_num_data: Option<u16>,
    pub expected_num_coding: Option<u16>,
    pub coding_summary: CodingHeaderSummary,
}

#[derive(Clone, Default)]
pub(super) struct ShredBatch {
    observed: Option<ObservedFec>,
    pub(super) recovery: Recovery,
    pub(super) data_shreds: HashMap<u32, Shred>,
    pub(super) code_shreds: HashMap<u32, Shred>,
    required_data: Option<usize>,
    required_data_from_data: Option<usize>,
    required_data_from_code: Option<usize>,
    data_complete_seen: bool,
    expected_first_coding_index: Option<u32>,
    expected_num_data: Option<u16>,
    expected_num_coding: Option<u16>,
    dup_data: usize,
    dup_code: usize,
}

impl ShredBatch {
    fn update_required_data(&mut self, required: usize) {
        self.required_data = Some(self.required_data.map_or(required, |cur| cur.max(required)));
    }

    fn update_required_data_from_data(&mut self, required: usize) {
        self.required_data_from_data = Some(
            self.required_data_from_data
                .map_or(required, |cur| cur.max(required)),
        );
        self.update_required_data(required);
    }

    fn update_required_data_from_code(&mut self, required: usize) {
        self.required_data_from_code = Some(
            self.required_data_from_code
                .map_or(required, |cur| cur.max(required)),
        );
        self.update_required_data(required);
    }

    pub(super) fn needs_recovery(&self, checked: bool) -> bool {
        let count = self.buffered();
        let data = self.data_shreds.len();
        if count < shred::DATA_SHREDS_PER_FEC_BLOCK
            || (!checked
                && (data >= shred::DATA_SHREDS_PER_FEC_BLOCK || self.code_shreds.is_empty()))
        {
            return false;
        }
        match &self.recovery {
            Recovery::Waiting => true,
            Recovery::Mixed(result) => {
                checked && data == shred::DATA_SHREDS_PER_FEC_BLOCK && result.get() == Some(&false)
            }
            Recovery::Finished => false,
        }
    }

    pub(super) fn take_recovery_inputs(
        &mut self,
        checked: bool,
    ) -> Option<(Vec<Shred>, Option<Arc<OnceLock<bool>>>)> {
        if !self.needs_recovery(checked) {
            return None;
        }
        let inputs = self.data_shreds.values().chain(self.code_shreds.values());
        if inputs.clone().any(|shred| shred.check_simd0504().is_err()) {
            self.recovery = Recovery::Finished;
            return None;
        }
        let inputs = inputs.cloned().collect();
        let ticket = if self.data_shreds.len() == shred::DATA_SHREDS_PER_FEC_BLOCK || !checked {
            self.recovery = Recovery::Finished;
            None
        } else {
            let result = Arc::new(OnceLock::new());
            self.recovery = Recovery::Mixed(result.clone());
            Some(result)
        };
        Some((inputs, ticket))
    }

    pub(super) fn accept_observation(&mut self, id: &FecCommitment, shred: &Shred) -> bool {
        if let Some(observed) = &mut self.observed {
            return observed.accepts(id, shred);
        }
        let mut observed = ObservedFec {
            commitment: id.clone(),
            data: Default::default(),
        };
        if !observed.accepts(id, shred) {
            return false;
        }
        self.observed = Some(observed);
        true
    }

    pub(super) fn insert_data_shred(&mut self, shred: Shred, metrics: &ShredMetrics) -> bool {
        let index = shred.index();
        if let Some(existing) = self.data_shreds.get(&index) {
            if existing.payload() != shred.payload() {
                metrics.inc_duplicate_conflict();
            }
            self.dup_data += 1;
            return false;
        }
        if shred.data_complete() {
            self.data_complete_seen = true;
            self.update_required_data_from_data((index - shred.fec_set_index()) as usize + 1);
        }
        self.data_shreds.insert(index, shred);
        true
    }

    pub(super) fn insert_code_shred(&mut self, shred: Shred, metrics: &ShredMetrics) -> bool {
        let Some(header) = decode_coding_header(&shred) else {
            return false;
        };
        if header.first_coding_index != shred.fec_set_index()
            || self
                .expected_num_data
                .is_some_and(|n| n != header.num_data_shreds)
            || self
                .expected_num_coding
                .is_some_and(|n| n != header.num_coding_shreds)
        {
            metrics.inc_fec_mismatch();
            return false;
        }
        let index = shred.index();
        if let Some(existing) = self.code_shreds.get(&index) {
            if existing.payload() != shred.payload() {
                metrics.inc_duplicate_conflict();
            }
            self.dup_code += 1;
            return false;
        }
        self.expected_first_coding_index = Some(header.first_coding_index);
        self.expected_num_data = Some(header.num_data_shreds);
        self.expected_num_coding = Some(header.num_coding_shreds);
        self.update_required_data_from_code(header.num_data_shreds as usize);
        self.code_shreds.insert(index, shred);
        true
    }

    pub(super) fn status(&self, fec_set: u32) -> BatchStatus {
        let required = self.required_data;
        let mut missing = Vec::new();
        if let Some(req) = required {
            for idx in fec_set..(fec_set + req as u32) {
                if !self.data_shreds.contains_key(&idx) {
                    missing.push(idx);
                    if missing.len() >= 12 {
                        break;
                    }
                }
            }
        }
        let ranges = missing_ranges(fec_set, required, &self.data_shreds);
        BatchStatus {
            data_len: self.data_shreds.len(),
            code_len: self.code_shreds.len(),
            required_data: required,
            required_data_from_data: self.required_data_from_data,
            required_data_from_code: self.required_data_from_code,
            data_complete_seen: self.data_complete_seen,
            missing,
            missing_ranges: ranges,
            dup_data: self.dup_data,
            dup_code: self.dup_code,
            expected_first_coding_index: self.expected_first_coding_index,
            expected_num_data: self.expected_num_data,
            expected_num_coding: self.expected_num_coding,
            coding_summary: summarize_coding_headers(&self.code_shreds),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct CodingHeaderInfo {
    pub(super) num_data_shreds: u16,
    pub(super) num_coding_shreds: u16,
    position: u16,
    pub(super) first_coding_index: u32,
}

#[derive(Clone, Debug, Default)]
pub struct CodingHeaderSummary {
    pub parsed: usize,
    pub invalid: usize,
    pub num_data_shreds: Vec<usize>,
    pub num_coding_shreds: Vec<usize>,
    pub first_coding_indices: Vec<u32>,
    pub positions_preview: Vec<u16>,
}

impl CodingHeaderSummary {
    pub(super) fn describe(&self) -> String {
        format!(
            "parsed={} invalid={} num_data={:?} num_coding={:?} first_coding_index={:?} pos_sample={:?}",
            self.parsed,
            self.invalid,
            self.num_data_shreds,
            self.num_coding_shreds,
            self.first_coding_indices,
            self.positions_preview
        )
    }
}

pub(super) fn decode_coding_header(shred: &Shred) -> Option<CodingHeaderInfo> {
    if !matches!(shred, Shred::ShredCode(_)) {
        return None;
    }
    let bytes = shred.payload().as_ref();
    if bytes.len() < COMMON_HEADER_LEN + CODING_HEADER_LEN {
        return None;
    }
    let num_data_shreds =
        u16::from_le_bytes([bytes[COMMON_HEADER_LEN], bytes[COMMON_HEADER_LEN + 1]]);
    let num_coding_shreds =
        u16::from_le_bytes([bytes[COMMON_HEADER_LEN + 2], bytes[COMMON_HEADER_LEN + 3]]);
    let position = u16::from_le_bytes([bytes[COMMON_HEADER_LEN + 4], bytes[COMMON_HEADER_LEN + 5]]);
    if num_data_shreds == 0 {
        return None;
    }
    let first_coding_index = shred.index().checked_sub(position as u32)?;

    Some(CodingHeaderInfo {
        num_data_shreds,
        num_coding_shreds,
        position,
        first_coding_index,
    })
}

fn summarize_coding_headers(code_shreds: &HashMap<u32, Shred>) -> CodingHeaderSummary {
    let mut summary = CodingHeaderSummary::default();
    let mut num_data = BTreeSet::new();
    let mut num_coding = BTreeSet::new();
    let mut first_indices = BTreeSet::new();

    for shred in code_shreds.values() {
        if let Some(header) = decode_coding_header(shred) {
            summary.parsed += 1;
            num_data.insert(header.num_data_shreds as usize);
            num_coding.insert(header.num_coding_shreds as usize);
            first_indices.insert(header.first_coding_index);
            if summary.positions_preview.len() < 8 {
                summary.positions_preview.push(header.position);
            }
        } else {
            summary.invalid += 1;
        }
    }

    summary.num_data_shreds = num_data.into_iter().collect();
    summary.num_coding_shreds = num_coding.into_iter().collect();
    summary.first_coding_indices = first_indices.into_iter().collect();
    summary
}

fn missing_ranges(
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
