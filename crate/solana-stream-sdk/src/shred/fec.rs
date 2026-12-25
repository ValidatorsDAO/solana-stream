//! Fixed 32:32 erasure batches, following Agave v4.5.0-rc.1's
//! `ledger/src/shred/{filter,merkle}.rs`.

use std::sync::LazyLock;

use reed_solomon_erasure::ReedSolomon;

use super::{field::Field, *};

const DATA: usize = DATA_SHREDS_PER_FEC_BLOCK;
const TOTAL: usize = DATA + CODING_SHREDS_PER_FEC_BLOCK;
static CODEC: LazyLock<ReedSolomon<Field>> =
    LazyLock::new(|| ReedSolomon::new(DATA, TOTAL - DATA).expect("fixed 32:32 erasure config"));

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

/// Verify a fixed FEC set against its committed Merkle root and return all 32
/// data shreds in index order. Accepts 32–64 distinct, sanitized data/coding shreds.
/// Validates received and reconstructed headers, data padding and parity even
/// when all data shreds arrived. Signatures can differ over the same root.
/// Authenticate input shreds against the trusted slot leader before calling
/// this function if leader authenticity is required.
pub fn recover_fec_set<'a>(
    shreds: impl IntoIterator<Item = &'a Shred>,
) -> Result<Vec<Shred>, ShredError> {
    let bad = ShredError::InconsistentFecSet;
    let mut inputs = shreds.into_iter();
    let reference = inputs.next().ok_or(ShredError::TooFewDataShards)?;
    reference.check_simd0504()?;
    let resigned = reference.variant().resigned();
    let data_variant = ShredVariant::MerkleData {
        proof_size: PROOF_ENTRIES_FOR_32_32_BATCH,
        resigned,
    };
    let code_variant = ShredVariant::MerkleCode {
        proof_size: PROOF_ENTRIES_FOR_32_32_BATCH,
        resigned,
    };
    let mut received = [None; TOTAL];
    let chain = reference.chained_merkle_root()?;
    let root = reference.merkle_root()?;
    let mut count = 0;
    for shred in std::iter::once(reference).chain(inputs) {
        shred.check_simd0504()?;
        if shred.slot() != reference.slot()
            || shred.version() != reference.version()
            || shred.fec_set_index() != reference.fec_set_index()
            || shred.variant().resigned() != resigned
            || shred.chained_merkle_root()? != chain
        {
            return Err(bad);
        }
        let pos = (shred.index() - reference.fec_set_index()) as usize
            + if shred.is_code() { DATA } else { 0 };
        if received[pos].replace(shred).is_some() {
            return Err(bad);
        }
        count += 1;
    }
    if count < DATA {
        return Err(ShredError::TooFewDataShards);
    }

    let data_end = get_chained_merkle_root_offset(
        DATA_SHRED_PAYLOAD_SIZE,
        SIZE_OF_DATA_SHRED_HEADERS,
        data_variant.proof_size(),
        resigned,
    )?;
    let code_end = get_chained_merkle_root_offset(
        CODE_SHRED_PAYLOAD_SIZE,
        SIZE_OF_CODING_SHRED_HEADERS,
        code_variant.proof_size(),
        resigned,
    )?;
    // Reconstruct in the final payload buffers.
    let mut payloads: Vec<_> = (0..TOTAL)
        .map(|pos| {
            let coding = pos >= DATA;
            let (size, end) = if coding {
                (CODE_SHRED_PAYLOAD_SIZE, code_end)
            } else {
                (DATA_SHRED_PAYLOAD_SIZE, data_end)
            };
            let mut bytes = vec![0u8; size];
            bytes[..SIZE_OF_SIGNATURE].copy_from_slice(reference.signature().as_ref());
            bytes[end..end + SIZE_OF_MERKLE_ROOT].copy_from_slice(chain.as_ref());
            if coding {
                let position = pos - DATA;
                bytes[64] = code_variant.into();
                bytes[65..73].copy_from_slice(&reference.slot().to_le_bytes());
                bytes[73..77]
                    .copy_from_slice(&(reference.fec_set_index() + position as u32).to_le_bytes());
                bytes[77..79].copy_from_slice(&reference.version().to_le_bytes());
                bytes[79..83].copy_from_slice(&reference.fec_set_index().to_le_bytes());
                bytes[83..85].copy_from_slice(&(DATA as u16).to_le_bytes());
                bytes[85..87].copy_from_slice(&((TOTAL - DATA) as u16).to_le_bytes());
                bytes[87..89].copy_from_slice(&(position as u16).to_le_bytes());
            }
            if let Some(shred) = received[pos] {
                let start = if coding {
                    SIZE_OF_CODING_SHRED_HEADERS
                } else {
                    SIZE_OF_SIGNATURE
                };
                bytes[start..end].copy_from_slice(&shred.payload()[start..end]);
            }
            bytes
        })
        .collect();
    let missing_data = received[..DATA].contains(&None);
    if missing_data {
        let mut shards: Vec<_> = payloads
            .iter_mut()
            .enumerate()
            .map(|(pos, bytes)| {
                let span = if pos < DATA {
                    SIZE_OF_SIGNATURE..data_end
                } else {
                    SIZE_OF_CODING_SHRED_HEADERS..code_end
                };
                (&mut bytes[span], received[pos].is_some())
            })
            .collect();
        if count == DATA {
            // Any 32 distinct shards define a unique codeword. Compute only the
            // missing parity and check the whole committed tree below.
            CODEC.reconstruct(&mut shards).map_err(|_| bad.clone())?;
        } else {
            CODEC
                .reconstruct_data(&mut shards)
                .map_err(|_| bad.clone())?;
        }
    }
    if !missing_data || count > DATA {
        // With extra supplied shards, reconstruct_data can ignore some parity.
        // Re-encode every parity row and compare the received bytes below.
        let (data, parity) = payloads.split_at_mut(DATA);
        let data: Vec<_> = data
            .iter()
            .map(|p| &p[SIZE_OF_SIGNATURE..data_end])
            .collect();
        let mut parity: Vec<_> = parity
            .iter_mut()
            .map(|p| &mut p[SIZE_OF_CODING_SHRED_HEADERS..code_end])
            .collect();
        CODEC
            .encode_sep(&data, &mut parity)
            .map_err(|_| bad.clone())?;
    }

    // Binary heap layout: leaves occupy [64,128); the root is at 1.
    let mut tree: [Hash; 2 * TOTAL] = std::array::from_fn(|_| Hash::default());
    for (pos, bytes) in payloads.iter().enumerate() {
        let end = if pos < DATA { data_end } else { code_end };
        tree[TOTAL + pos] = merkle::leaf(&bytes[SIZE_OF_SIGNATURE..end + SIZE_OF_MERKLE_ROOT]);
    }
    for pos in (1..TOTAL).rev() {
        tree[pos] = merkle::join_nodes(tree[2 * pos].as_ref(), tree[2 * pos + 1].as_ref());
    }
    if tree[1] != root {
        return Err(bad);
    }

    let mut data_shreds = Vec::with_capacity(DATA);
    let mut layout = FecData::default();
    for (pos, mut bytes) in payloads.into_iter().enumerate() {
        let coding = pos >= DATA;
        let proof_start = (if coding { code_end } else { data_end }) + SIZE_OF_MERKLE_ROOT;
        if let Some(shred) = received[pos] {
            // Extra parity supplied by the caller must match the re-encoding.
            if shred.payload()[SIZE_OF_SIGNATURE..proof_start]
                != bytes[SIZE_OF_SIGNATURE..proof_start]
            {
                return Err(bad);
            }
        }
        let mut node = TOTAL + pos;
        for offset in 0..PROOF_ENTRIES_FOR_32_32_BATCH as usize {
            let start = proof_start + offset * SIZE_OF_MERKLE_PROOF_ENTRY;
            let expected = &tree[node ^ 1].as_ref()[..SIZE_OF_MERKLE_PROOF_ENTRY];
            if let Some(shred) = received[pos] {
                if &shred.payload()[start..start + SIZE_OF_MERKLE_PROOF_ENTRY] != expected {
                    return Err(bad);
                }
            } else if !coding {
                bytes[start..start + SIZE_OF_MERKLE_PROOF_ENTRY].copy_from_slice(expected);
            }
            node >>= 1;
        }
        if coding {
            continue;
        }
        let data = match received[pos] {
            Some(original) => original.clone(),
            None => Shred::new_from_serialized_shred(bytes)?,
        };
        data.check_simd0504()?;
        if data.slot() != reference.slot()
            || data.version() != reference.version()
            || data.fec_set_index() != reference.fec_set_index()
            || data.index() != reference.fec_set_index() + pos as u32
            || data.variant() != data_variant
        {
            return Err(bad);
        }
        let Shred::ShredData(shred) = &data else {
            return Err(bad);
        };
        layout.observe(shred)?;
        data_shreds.push(data);
    }
    Ok(data_shreds)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parent_and_padding_rules_hold_in_both_arrival_orders() {
        for (one, two) in [
            ((4, 10, 5, 8, false), (6, 10, 1, 8, false)), // nonempty after partial
            ((4, 10, 0, 8, false), (31, 10, 8, 8, false)), // padding requires final completion
            ((4, 10, 8, 8, false), (5, 11, 8, 8, false)), // parent differs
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
