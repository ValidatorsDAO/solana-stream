//! Decode the Solana ledger wire format shared by UDP and gRPC entry streams.
//!
//! Transaction v1 is not compatible with a bincode/serde transaction decoder.
//! Use the current Agave Entry schema for legacy, v0 and v1 transactions alike.

use crate::{Result, SolanaStreamError};
use solana_entry::entry::Entry;
use solana_transaction::versioned::VersionedTransaction;

/// Decode serialized entries, including mixed legacy, v0 and v1 transactions.
///
/// This decodes the wire format; it does not verify transaction signatures or
/// establish that the entries belong to a confirmed or finalized block.
pub fn decode_entries(data: &[u8]) -> Result<Vec<Entry>> {
    wincode::deserialize(data)
        .map_err(|e| SolanaStreamError::Serialization(format!("entry decode failed: {e}")))
}

/// Decode a single serialized Solana transaction (`Legacy`, `V0`, or SIMD-0385 `V1`),
/// such as a `ShredsQuicTransaction::raw_tx` payload.
pub fn decode_transaction(data: &[u8]) -> Result<VersionedTransaction> {
    wincode::deserialize(data)
        .map_err(|e| SolanaStreamError::Serialization(format!("transaction decode failed: {e}")))
}
