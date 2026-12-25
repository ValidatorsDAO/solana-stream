//! Data shreds.

use super::{
    headers::{
        capacity, get_chained_merkle_root_offset, get_proof_offset,
        get_retransmitter_signature_offset, CommonHeader, DataHeader, Payload,
    },
    merkle,
    variant::{ShredType, ShredVariant},
    wire, ShredError, DATA_SHRED_PAYLOAD_SIZE, FLAG_LAST_SHRED_IN_SLOT,
    FLAG_SHRED_TICK_REFERENCE_MASK, MAX_DATA_SHREDS_PER_SLOT, SIZE_OF_DATA_SHRED_HEADERS,
    SIZE_OF_MERKLE_ROOT, SIZE_OF_SIGNATURE,
};
use bytes::Bytes;
use solana_hash::Hash;
use solana_signature::Signature;

/// A data shred: headers, entry bytes, the chained Merkle root, the Merkle proof and,
/// when resigned, the retransmitter's signature (`merkle::ShredData`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShredData {
    common_header: CommonHeader,
    data_header: DataHeader,
    payload: Payload,
}

impl ShredData {
    const SIZE_OF_PAYLOAD: usize = DATA_SHRED_PAYLOAD_SIZE;
    const SIZE_OF_HEADERS: usize = SIZE_OF_DATA_SHRED_HEADERS;
    // Everything after the signature is erasure coded (`ERASURE_SHARD_START_OFFSET`).
    const ERASURE_SHARD_START_OFFSET: usize = SIZE_OF_SIGNATURE;

    impl_merkle_shred!();

    /// `ShredData::from_payload` in `merkle.rs`: at least [`DATA_SHRED_PAYLOAD_SIZE`]
    /// bytes, cut to that size, then [`Self::sanitize`].
    pub(super) fn from_payload(mut payload: Bytes) -> Result<Self, ShredError> {
        if payload.len() < Self::SIZE_OF_PAYLOAD {
            return Err(ShredError::InvalidPayloadSize(payload.len()));
        }
        payload.truncate(Self::SIZE_OF_PAYLOAD);
        let truncated = || ShredError::TruncatedHeaders(payload.len());
        let common_header = CommonHeader::read(&payload)?;
        let data_header = DataHeader {
            parent_offset: wire::read_u16(&payload, wire::OFFSET_OF_PARENT_OFFSET)
                .ok_or_else(truncated)?,
            flags: *payload.get(wire::OFFSET_OF_FLAGS).ok_or_else(truncated)?,
            size: wire::read_u16(&payload, wire::OFFSET_OF_DATA_SIZE).ok_or_else(truncated)?,
        };
        if !matches!(common_header.variant, ShredVariant::MerkleData { .. }) {
            return Err(ShredError::InvalidShredVariant);
        }
        let shred = Self {
            common_header,
            data_header,
            payload: Payload(payload),
        };
        shred.sanitize()?;
        Ok(shred)
    }

    /// `ShredData::get_data` in `merkle.rs`: `shred[88..size]`, where `size` (the data
    /// header's size field, headers included) is at least the headers and at most the
    /// headers plus the capacity.
    pub(super) fn get_data(
        shred: &[u8],
        proof_size: u8,
        resigned: bool,
        size: u16,
    ) -> Result<&[u8], ShredError> {
        let size = usize::from(size);
        let data_buffer_size = capacity(
            Self::SIZE_OF_PAYLOAD,
            Self::SIZE_OF_HEADERS,
            proof_size,
            resigned,
        )?;
        (Self::SIZE_OF_HEADERS..=Self::SIZE_OF_HEADERS + data_buffer_size)
            .contains(&size)
            .then(|| shred.get(Self::SIZE_OF_HEADERS..size))
            .flatten()
            .ok_or(ShredError::InvalidDataSize {
                size: size as u16,
                payload: shred.len(),
            })
    }

    /// The entry bytes this shred carries (`data`).
    pub fn data(&self) -> Result<&[u8], ShredError> {
        Self::get_data(
            &self.payload,
            self.common_header.variant.proof_size(),
            self.common_header.variant.resigned(),
            self.data_header.size,
        )
    }

    /// The parent slot: `slot - parent_offset`; a zero offset is valid only in slot 0
    /// (`ShredData::parent` in `traits.rs`).
    pub fn parent(&self) -> Result<u64, ShredError> {
        let slot = self.common_header.slot;
        let parent_offset = self.data_header.parent_offset;
        if parent_offset == 0 && slot != 0 {
            return Err(ShredError::InvalidParentOffset {
                slot,
                parent_offset,
            });
        }
        slot.checked_sub(u64::from(parent_offset))
            .ok_or(ShredError::InvalidParentOffset {
                slot,
                parent_offset,
            })
    }

    /// The flags byte: the reference tick and the data-complete and last-in-slot bits.
    pub fn flags(&self) -> u8 {
        self.data_header.flags
    }

    /// The tick of the slot this shred's entries were made at, saturated at 63.
    pub fn reference_tick(&self) -> u8 {
        self.data_header.flags & FLAG_SHRED_TICK_REFERENCE_MASK
    }

    pub fn last_in_slot(&self) -> bool {
        self.data_header.flags & FLAG_LAST_SHRED_IN_SLOT == FLAG_LAST_SHRED_IN_SLOT
    }

    pub fn data_complete(&self) -> bool {
        wire::is_data_complete(self.data_header.flags)
    }

    /// `index - fec_set_index` (`shred_data::erasure_shard_index`).
    fn erasure_shard_index(&self) -> Result<usize, ShredError> {
        self.common_header
            .index
            .checked_sub(self.common_header.fec_set_index)
            .and_then(|index| usize::try_from(index).ok())
            .ok_or(ShredError::InvalidErasureShardIndex)
    }

    /// `ShredData::sanitize` in `merkle.rs`, then `shred_data::sanitize`, in their order.
    pub fn sanitize(&self) -> Result<(), ShredError> {
        if !matches!(self.common_header.variant, ShredVariant::MerkleData { .. }) {
            return Err(ShredError::InvalidShredVariant);
        }
        let _ = self.merkle_proof()?;
        if self.payload.len() != Self::SIZE_OF_PAYLOAD {
            return Err(ShredError::InvalidPayloadSize(self.payload.len()));
        }
        let index = self.common_header.index;
        if index as usize >= MAX_DATA_SHREDS_PER_SLOT {
            return Err(ShredError::InvalidShredIndex(ShredType::Data, index));
        }
        // LAST_SHRED_IN_SLOT includes DATA_COMPLETE_SHRED.
        let flags = self.data_header.flags;
        if flags & FLAG_LAST_SHRED_IN_SLOT != 0 && !wire::is_data_complete(flags) {
            return Err(ShredError::InvalidShredFlags(flags));
        }
        let _data = self.data()?;
        let _parent = self.parent()?;
        let _shard_index = self.erasure_shard_index()?;
        let _erasure_shard = self.erasure_shard()?;
        Ok(())
    }
}
