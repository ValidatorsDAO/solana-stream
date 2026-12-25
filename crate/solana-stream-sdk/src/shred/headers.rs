//! The headers, and where the parts of a payload are.

use super::{
    variant::ShredVariant, wire, ShredError, SIZE_OF_MERKLE_PROOF_ENTRY, SIZE_OF_MERKLE_ROOT,
    SIZE_OF_SIGNATURE,
};
use bytes::Bytes;
use solana_signature::Signature;
use std::ops::Deref;

/// `ShredCommonHeader` in `shred.rs`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct CommonHeader {
    pub(super) signature: Signature,
    pub(super) variant: ShredVariant,
    pub(super) slot: u64,
    pub(super) index: u32,
    pub(super) version: u16,
    pub(super) fec_set_index: u32,
}

impl CommonHeader {
    /// Reads the header from a payload of at least [`SIZE_OF_COMMON_SHRED_HEADER`] bytes.
    #[inline]
    pub(super) fn read(payload: &[u8]) -> Result<Self, ShredError> {
        let truncated = || ShredError::TruncatedHeaders(payload.len());
        Ok(Self {
            signature: wire::get_signature(payload).ok_or_else(truncated)?,
            variant: wire::get_shred_variant(payload)?,
            slot: wire::get_slot(payload).ok_or_else(truncated)?,
            index: wire::get_index(payload).ok_or_else(truncated)?,
            version: wire::get_version(payload).ok_or_else(truncated)?,
            fec_set_index: wire::get_fec_set_index(payload).ok_or_else(truncated)?,
        })
    }
}

/// `DataShredHeader` in `shred.rs`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct DataHeader {
    pub(super) parent_offset: u16,
    pub(super) flags: u8,
    /// Headers plus data.
    pub(super) size: u16,
}

/// `CodingShredHeader` in `shred.rs`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct CodingHeader {
    pub(super) num_data_shreds: u16,
    pub(super) num_coding_shreds: u16,
    /// In `0..num_coding_shreds`.
    pub(super) position: u16,
}

/// The capacity of a shred's erasure-coded buffer after its headers: for a data shred
/// the most entry bytes it can carry (`capacity` in `merkle.rs`'s `impl_merkle_shred!`).
#[inline]
pub(super) fn capacity(
    size_of_payload: usize,
    size_of_headers: usize,
    proof_size: u8,
    resigned: bool,
) -> Result<usize, ShredError> {
    size_of_payload
        .checked_sub(
            size_of_headers
                + SIZE_OF_MERKLE_ROOT
                + usize::from(proof_size) * SIZE_OF_MERKLE_PROOF_ENTRY
                + if resigned { SIZE_OF_SIGNATURE } else { 0 },
        )
        .ok_or(ShredError::InvalidProofSize(proof_size))
}

/// `get_chained_merkle_root_offset` in `merkle.rs`: right after the buffer.
#[inline]
pub(super) fn get_chained_merkle_root_offset(
    size_of_payload: usize,
    size_of_headers: usize,
    proof_size: u8,
    resigned: bool,
) -> Result<usize, ShredError> {
    Ok(size_of_headers + capacity(size_of_payload, size_of_headers, proof_size, resigned)?)
}

/// `get_proof_offset` in `merkle.rs`: after the chained Merkle root.
#[inline]
pub(super) fn get_proof_offset(
    size_of_payload: usize,
    size_of_headers: usize,
    proof_size: u8,
    resigned: bool,
) -> Result<usize, ShredError> {
    Ok(
        get_chained_merkle_root_offset(size_of_payload, size_of_headers, proof_size, resigned)?
            + SIZE_OF_MERKLE_ROOT,
    )
}

/// `get_retransmitter_signature_offset` in `merkle.rs`: after the proof, and only for a
/// resigned variant.
#[inline]
pub(super) fn get_retransmitter_signature_offset(
    size_of_payload: usize,
    size_of_headers: usize,
    proof_size: u8,
    resigned: bool,
) -> Result<usize, ShredError> {
    if !resigned {
        return Err(ShredError::InvalidShredVariant);
    }
    let proof_offset = get_proof_offset(size_of_payload, size_of_headers, proof_size, resigned)?;
    Ok(proof_offset + usize::from(proof_size) * SIZE_OF_MERKLE_PROOF_ENTRY)
}

/// A shred's bytes (`shred::Payload` in Agave): read it as `&[u8]` (it derefs to one, and
/// `as_ref()` gives one), and clone it without copying.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Payload(pub(super) Bytes);

impl Deref for Payload {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.0
    }
}

impl AsRef<[u8]> for Payload {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl From<Payload> for Vec<u8> {
    fn from(payload: Payload) -> Self {
        payload.0.to_vec()
    }
}
