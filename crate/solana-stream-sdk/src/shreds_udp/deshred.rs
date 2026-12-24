//! From the data shreds of a component to its content.

use crate::{
    block_marker::{classify_block_marker, decode_block_component, BlockComponentPayload},
    shred::{self, Shred},
    Result, SolanaStreamError,
};

pub(super) fn deshred_payload(shreds: &[Shred]) -> Result<Vec<u8>> {
    shred::deshred(shreds.iter().map(Shred::payload))
        .map_err(|e| SolanaStreamError::Serialization(format!("deshred failed: {e}")))
}

/// Attempt to deshred a batch of shreds into `Entry` items.
///
/// A block marker payload yields an empty vector; use
/// [`deshred_shreds_to_component`] to learn the marker kind.
///
/// The same empty vector is returned for an empty entry batch, a block marker and an
/// `Unknown` payload, so the three cannot be told apart here; use
/// [`deshred_shreds_to_component`] when that matters.
pub fn deshred_shreds_to_entries(shreds: &[Shred]) -> Result<Vec<solana_entry::entry::Entry>> {
    let data = deshred_payload(shreds)?;
    if classify_block_marker(&data).is_some() {
        return Ok(Vec::new());
    }

    crate::decode_entries(&data)
}

/// Attempt to deshred a batch of shreds into an entry batch or a block marker.
pub fn deshred_shreds_to_component(shreds: &[Shred]) -> Result<BlockComponentPayload> {
    decode_block_component(&deshred_payload(shreds)?)
}
