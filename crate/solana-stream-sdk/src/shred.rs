//! Shreds as Agave 4.5.2 puts them on the wire: decoding, the checks Agave's `sanitize`
//! makes, the Merkle root, the leader's signature and deshredding, without
//! `solana-ledger`.
//!
//! Each piece follows `solana-ledger` 4.4.1 and names the function it follows there:
//! `src/shred.rs` (variants, headers, [`Shred`]), `src/shred/merkle.rs` (payload layout,
//! decoding, Merkle root), `src/shred/shred_data.rs` and `src/shred/shred_code.rs`
//! (`sanitize`), `src/shred/merkle_tree.rs` (the tree), `src/shred/wire.rs` ([`wire`]),
//! `src/sigverify_shreds.rs` ([`wire::verify_shred`]) and `src/shredder.rs` ([`deshred`]).
//! The SDK's differential tests run it and `solana-ledger` 4.5.2 on the same bytes,
//! corrupted ones included.
//!
//! Agave 4.5.2 produces and accepts only Merkle shreds whose erasure batches chain to
//! the previous batch's Merkle root. It also accepts batches that leave room for a
//! retransmitter's signature, which leaders before 4.5 made at the end of a slot. Legacy
//! shreds and unchained Merkle shreds were removed from Agave before 4.4, and their
//! variant bytes are rejected here as they are there.
//!
//! ```
//! use solana_stream_sdk::shred::{wire, Shred};
//!
//! # fn leader_of(_slot: u64) -> Option<solana_pubkey::Pubkey> { None }
//! fn accept(datagram: &[u8]) -> Option<Shred> {
//!     // Find the slot's leader, check its signature, then decode.
//!     let leader = leader_of(wire::get_slot(datagram)?)?;
//!     if !wire::verify_shred(datagram, &leader) {
//!         return None;
//!     }
//!     Shred::new_from_serialized_shred(datagram).ok()
//! }
//! # assert!(accept(&[0u8; 1203]).is_none());
//! ```

use solana_signature::SIGNATURE_BYTES;
use thiserror::Error;

#[macro_use]
mod common;
mod code;
mod codec;
mod data;
mod fec;
mod headers;
mod merkle;
mod types;
mod variant;

pub use code::ShredCode;
pub use data::ShredData;
pub use fec::recover_fec_set;
pub(crate) use fec::FecData;

pub use headers::Payload;
use headers::{
    get_chained_merkle_root_offset, get_proof_offset, get_retransmitter_signature_offset,
};
pub use types::{deshred, Shred};
pub use variant::{ShredType, ShredVariant};
pub mod wire;

/// Agave's alias for [`wire`] (`shred::layout`). The readers it shares with
/// `solana_ledger::shred::layout` keep their names; `get_shred` takes the packet's bytes and
/// `get_flags` returns a `u8`, and the functions that write or take packets are absent
/// (`docs/migration-v5.md` in the repository lists them).
pub use self::wire as layout;

/// Bytes of the nonce a repair response appends to the shred (`SIZE_OF_NONCE`).
pub const SIZE_OF_NONCE: usize = 4;
/// Bytes of the leader's Ed25519 signature at the start of every shred.
pub const SIZE_OF_SIGNATURE: usize = SIGNATURE_BYTES;
/// Signature, variant, slot, index, version and FEC set index
/// (`SIZE_OF_COMMON_SHRED_HEADER` in `shred.rs`).
pub const SIZE_OF_COMMON_SHRED_HEADER: usize = 83;
/// Common header plus parent offset, flags and size (`SIZE_OF_DATA_SHRED_HEADERS`).
pub const SIZE_OF_DATA_SHRED_HEADERS: usize = 88;
/// Common header plus the coding header (`SIZE_OF_CODING_SHRED_HEADERS`).
pub const SIZE_OF_CODING_SHRED_HEADERS: usize = 89;
/// Bytes of a Merkle root (`SIZE_OF_MERKLE_ROOT` in `merkle_tree.rs`).
pub const SIZE_OF_MERKLE_ROOT: usize = 32;
/// Bytes of one Merkle proof entry (`SIZE_OF_MERKLE_PROOF_ENTRY` in `merkle_tree.rs`).
pub const SIZE_OF_MERKLE_PROOF_ENTRY: usize = 20;
/// Target data shreds per erasure batch (`DATA_SHREDS_PER_FEC_BLOCK`).
pub const DATA_SHREDS_PER_FEC_BLOCK: usize = 32;
/// Coding shreds per erasure batch (`CODING_SHREDS_PER_FEC_BLOCK`).
pub const CODING_SHREDS_PER_FEC_BLOCK: usize = 32;
/// Proof entries of a 32:32 batch, the only batch Agave 4.4.1 makes
/// (`PROOF_ENTRIES_FOR_32_32_BATCH` in `merkle_tree.rs`).
pub const PROOF_ENTRIES_FOR_32_32_BATCH: u8 = 6;
/// Data shreds a slot can hold (`MAX_DATA_SHREDS_PER_SLOT`, from
/// `solana_cost_model::shred_limit::DEFAULT_MAX_DATA_SHREDS_PER_SLOT`).
pub const MAX_DATA_SHREDS_PER_SLOT: usize = 32_768;
/// Coding shreds a slot can hold (`MAX_CODE_SHREDS_PER_SLOT`).
pub const MAX_CODE_SHREDS_PER_SLOT: usize = MAX_DATA_SHREDS_PER_SLOT;
/// Payload of a coding shred (`merkle::ShredCode::SIZE_OF_PAYLOAD`, 1228).
pub const CODE_SHRED_PAYLOAD_SIZE: usize = solana_packet::PACKET_DATA_SIZE - SIZE_OF_NONCE;
/// Payload of a data shred (`merkle::ShredData::SIZE_OF_PAYLOAD`, 1203): the coding
/// payload's erasure-coded part plus the signature.
pub const DATA_SHRED_PAYLOAD_SIZE: usize =
    CODE_SHRED_PAYLOAD_SIZE - SIZE_OF_CODING_SHRED_HEADERS + SIZE_OF_SIGNATURE;

/// `ShredFlags::SHRED_TICK_REFERENCE_MASK` in `shred.rs`.
pub const FLAG_SHRED_TICK_REFERENCE_MASK: u8 = 0b0011_1111;
/// `ShredFlags::DATA_COMPLETE_SHRED`: the last data shred of an entry batch.
pub const FLAG_DATA_COMPLETE_SHRED: u8 = 0b0100_0000;
/// `ShredFlags::LAST_SHRED_IN_SLOT`, which includes [`FLAG_DATA_COMPLETE_SHRED`].
pub const FLAG_LAST_SHRED_IN_SLOT: u8 = 0b1100_0000;

const _: () = assert!(CODE_SHRED_PAYLOAD_SIZE == 1228);
const _: () = assert!(DATA_SHRED_PAYLOAD_SIZE == 1203);

/// Why a shred was rejected. The message of each variant is the one `solana-ledger`
/// 4.4.1 gives for the same input (`shred::Error`), except [`TruncatedHeaders`] (Agave
/// reports the header deserializer's `WincodeRead` error) and [`InvalidErasureShardIndex`]
/// (Agave prints the headers).
///
/// [`TruncatedHeaders`]: ShredError::TruncatedHeaders
/// [`InvalidErasureShardIndex`]: ShredError::InvalidErasureShardIndex
#[derive(Clone, Debug, Error, Eq, PartialEq)]
#[non_exhaustive]
pub enum ShredError {
    #[error("Invalid data size: {size}, payload: {payload}")]
    InvalidDataSize { size: u16, payload: usize },
    /// An erasure batch failed the cross-shred consistency or parity checks.
    #[error("Inconsistent FEC set")]
    InconsistentFecSet,
    #[error("Invalid deshred set")]
    InvalidDeshredSet,
    /// The shred's place in its erasure batch is outside the batch or the slot.
    #[error("Invalid erasure shard index")]
    InvalidErasureShardIndex,
    #[error("Invalid merkle proof")]
    InvalidMerkleProof,
    #[error("Invalid num coding shreds: {0}")]
    InvalidNumCodingShreds(u16),
    #[error("Invalid parent_offset: {parent_offset}, slot: {slot}")]
    InvalidParentOffset { slot: u64, parent_offset: u16 },
    #[error("Invalid payload size: {0}")]
    InvalidPayloadSize(usize),
    #[error("Invalid proof size: {0}")]
    InvalidProofSize(u8),
    #[error("Invalid shred flags: {0}")]
    InvalidShredFlags(u8),
    #[error("Invalid {0:?} shred index: {1}")]
    InvalidShredIndex(ShredType, u32),
    #[error("Invalid shred type")]
    InvalidShredType,
    #[error("Invalid shred variant")]
    InvalidShredVariant,
    /// Deshredding: a gap in the indices, or no data-complete flag on the last shred
    /// (Agave's `reed_solomon_erasure::Error::TooFewDataShards`).
    #[error("The number of provided data shards is smaller than the one in codec")]
    TooFewDataShards,
    /// Fewer bytes than the coding shred headers (Agave: `Error::WincodeRead`).
    #[error("Truncated shred headers: {0} bytes")]
    TruncatedHeaders(usize),
}
