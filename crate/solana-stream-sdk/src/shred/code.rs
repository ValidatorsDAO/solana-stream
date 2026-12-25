//! Coding shreds.

use super::{
    headers::{
        capacity, get_chained_merkle_root_offset, get_proof_offset,
        get_retransmitter_signature_offset, CodingHeader, CommonHeader, Payload,
    },
    merkle,
    variant::{ShredType, ShredVariant},
    wire, ShredError, CODE_SHRED_PAYLOAD_SIZE, DATA_SHREDS_PER_FEC_BLOCK, MAX_CODE_SHREDS_PER_SLOT,
    MAX_DATA_SHREDS_PER_SLOT, SIZE_OF_CODING_SHRED_HEADERS, SIZE_OF_MERKLE_ROOT, SIZE_OF_SIGNATURE,
};
use bytes::Bytes;
use solana_hash::Hash;
use solana_signature::Signature;

/// A coding shred: headers, an erasure-coded shard, the chained Merkle root, the Merkle
/// proof and, when resigned, the retransmitter's signature (`merkle::ShredCode`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShredCode {
    common_header: CommonHeader,
    pub(super) coding_header: CodingHeader,
    payload: Payload,
}

impl ShredCode {
    const SIZE_OF_PAYLOAD: usize = CODE_SHRED_PAYLOAD_SIZE;
    const SIZE_OF_HEADERS: usize = SIZE_OF_CODING_SHRED_HEADERS;
    // The headers are not erasure coded (`ERASURE_SHARD_START_OFFSET`).
    const ERASURE_SHARD_START_OFFSET: usize = Self::SIZE_OF_HEADERS;

    impl_merkle_shred!();

    /// `ShredCode::from_payload` in `merkle.rs`: the headers are read first (fewer bytes
    /// than the headers is [`ShredError::TruncatedHeaders`]), then at least
    /// [`CODE_SHRED_PAYLOAD_SIZE`] bytes, cut to that size, then [`Self::sanitize`].
    pub(super) fn from_payload(mut payload: Bytes) -> Result<Self, ShredError> {
        let truncated = || ShredError::TruncatedHeaders(payload.len());
        if payload.len() < Self::SIZE_OF_HEADERS {
            return Err(truncated());
        }
        let common_header = CommonHeader::read(&payload)?;
        let coding_header = CodingHeader {
            num_data_shreds: wire::read_u16(&payload, wire::OFFSET_OF_NUM_DATA_SHREDS)
                .ok_or_else(truncated)?,
            num_coding_shreds: wire::read_u16(&payload, wire::OFFSET_OF_NUM_CODING_SHREDS)
                .ok_or_else(truncated)?,
            position: wire::read_u16(&payload, wire::OFFSET_OF_POSITION).ok_or_else(truncated)?,
        };
        if !matches!(common_header.variant, ShredVariant::MerkleCode { .. }) {
            return Err(ShredError::InvalidShredVariant);
        }
        if payload.len() < Self::SIZE_OF_PAYLOAD {
            return Err(ShredError::InvalidPayloadSize(payload.len()));
        }
        payload.truncate(Self::SIZE_OF_PAYLOAD);
        let shred = Self {
            common_header,
            coding_header,
            payload: Payload(payload),
        };
        shred.sanitize()?;
        Ok(shred)
    }

    /// Data shreds in the erasure batch.
    pub fn num_data_shreds(&self) -> u16 {
        self.coding_header.num_data_shreds
    }

    /// Coding shreds in the erasure batch.
    pub fn num_coding_shreds(&self) -> u16 {
        self.coding_header.num_coding_shreds
    }

    /// This shred's place among the batch's coding shreds.
    pub fn position(&self) -> u16 {
        self.coding_header.position
    }

    /// The index of the batch's first coding shred: `index - position`
    /// (`ShredCode::first_coding_index` in `traits.rs`).
    pub fn first_coding_index(&self) -> Option<u32> {
        self.common_header
            .index
            .checked_sub(u32::from(self.coding_header.position))
    }

    /// `num_data_shreds + position`, when the batch fits the slot and the position the
    /// batch (`shred_code::erasure_shard_index`).
    fn erasure_shard_index(&self) -> Result<usize, ShredError> {
        self.checked_erasure_shard_index()
            .ok_or(ShredError::InvalidErasureShardIndex)
    }

    fn checked_erasure_shard_index(&self) -> Option<usize> {
        let CodingHeader {
            num_data_shreds,
            num_coding_shreds,
            position,
        } = self.coding_header;
        // The batch's last data and last coding shred stay below the slot's limits.
        if self
            .common_header
            .fec_set_index
            .checked_add(u32::from(num_data_shreds.checked_sub(1)?))? as usize
            >= MAX_DATA_SHREDS_PER_SLOT
        {
            return None;
        }
        if self
            .first_coding_index()?
            .checked_add(u32::from(num_coding_shreds.checked_sub(1)?))? as usize
            >= MAX_CODE_SHREDS_PER_SLOT
        {
            return None;
        }
        let num_data_shreds = usize::from(num_data_shreds);
        let num_coding_shreds = usize::from(num_coding_shreds);
        let fec_set_size = num_data_shreds.checked_add(num_coding_shreds)?;
        let index = usize::from(position).checked_add(num_data_shreds)?;
        (index < fec_set_size).then_some(index)
    }

    /// `ShredCode::sanitize` in `merkle.rs`, then `shred_code::sanitize`, in their order.
    pub fn sanitize(&self) -> Result<(), ShredError> {
        if !matches!(self.common_header.variant, ShredVariant::MerkleCode { .. }) {
            return Err(ShredError::InvalidShredVariant);
        }
        let _ = self.merkle_proof()?;
        if self.payload.len() != Self::SIZE_OF_PAYLOAD {
            return Err(ShredError::InvalidPayloadSize(self.payload.len()));
        }
        let index = self.common_header.index;
        if index as usize >= MAX_CODE_SHREDS_PER_SLOT {
            return Err(ShredError::InvalidShredIndex(ShredType::Code, index));
        }
        let num_coding_shreds = self.coding_header.num_coding_shreds;
        if usize::from(num_coding_shreds) > 8 * DATA_SHREDS_PER_FEC_BLOCK {
            return Err(ShredError::InvalidNumCodingShreds(num_coding_shreds));
        }
        let _shard_index = self.erasure_shard_index()?;
        let _erasure_shard = self.erasure_shard()?;
        Ok(())
    }
}
