//! Fixed 32:32 erasure-batch header and layout invariants (SIMD-0504).

use super::super::*;

pub(super) const DATA: usize = DATA_SHREDS_PER_FEC_BLOCK;
pub(super) const TOTAL: usize = DATA + CODING_SHREDS_PER_FEC_BLOCK;

impl Shred {
    /// Structural Family 1 checks for a decoded (already sanitized) shred.
    /// Authenticate the slot leader separately with [`Shred::verify`].
    pub fn check_simd0504(&self) -> Result<(), ShredError> {
        if self.proof_size() != PROOF_ENTRIES_FOR_32_32_BATCH {
            return Err(ShredError::InvalidProofSize(self.proof_size()));
        }
        self.check_fixed_fec()
    }

    pub(crate) fn check_fixed_fec(&self) -> Result<(), ShredError> {
        let base = self.fec_set_index();
        if !base.is_multiple_of(DATA as u32) || self.index() / DATA as u32 != base / DATA as u32 {
            return Err(ShredError::InvalidErasureShardIndex);
        }

        let position = (self.index() - base) as usize;
        match self {
            Shred::ShredCode(code) => {
                let header = code.coding_header;
                if usize::from(header.num_data_shreds) != DATA
                    || usize::from(header.num_coding_shreds) != TOTAL - DATA
                    || usize::from(header.position) != position
                {
                    return Err(ShredError::InvalidErasureShardIndex);
                }
            }
            Shred::ShredData(data) if data.data_complete() && position != DATA - 1 => {
                return Err(ShredError::InvalidShredFlags(data.flags()));
            }
            _ => {}
        }

        Ok(())
    }
}

/// Family 2 data-header constraints shared by ordered reconstruction and
/// first-arrival observations. Update extrema only after checking the new item.
#[derive(Clone, Copy, Default)]
pub(crate) struct FecData {
    parent: Option<u64>,
    first_partial: Option<u32>,
    last_nonempty: Option<u32>,
    last_complete: Option<bool>,
}

impl FecData {
    pub(crate) fn observe(&mut self, data: &ShredData) -> Result<(), ShredError> {
        self.record(
            data.index(),
            data.parent()?,
            data.data()?.len(),
            data.capacity()?,
            data.data_complete(),
        )
    }

    fn record(
        &mut self,
        index: u32,
        parent: u64,
        size: usize,
        capacity: usize,
        complete: bool,
    ) -> Result<(), ShredError> {
        let partial = size < capacity;
        let last = index as usize % DATA == DATA - 1;

        if self.parent.is_some_and(|prev| prev != parent)
            || (size != 0 && self.first_partial.is_some_and(|first| first < index))
            || (partial && self.last_nonempty.is_some_and(|end| end > index))
            || (partial && self.last_complete == Some(false))
            || (last && !complete && (partial || self.first_partial.is_some()))
        {
            return Err(ShredError::InconsistentFecSet);
        }

        self.parent = Some(parent);
        if partial {
            self.first_partial = Some(self.first_partial.map_or(index, |prev| prev.min(index)));
        }
        if size != 0 {
            self.last_nonempty = Some(self.last_nonempty.map_or(index, |prev| prev.max(index)));
        }
        if last {
            self.last_complete = Some(complete);
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parent_and_padding_rules_hold_in_both_arrival_orders() {
        for (one, two) in [
            ((4, 10, 5, 8, false), (6, 10, 1, 8, false)),
            ((4, 10, 0, 8, false), (31, 10, 8, 8, false)),
            ((4, 10, 8, 8, false), (5, 11, 8, 8, false)),
        ] {
            for pair in [[one, two], [two, one]] {
                let mut layout = FecData::default();
                let mut accepted = 0;
                for (id, parent, size, cap, end) in pair {
                    accepted += usize::from(layout.record(id, parent, size, cap, end).is_ok());
                }
                assert_eq!(accepted, 1);
            }
        }

        let mut valid = FecData::default();
        for (idx, len) in [(31, 0), (7, 0), (6, 3), (5, 8)] {
            valid.record(idx, 10, len, 8, idx == 31).unwrap();
        }
    }
}
