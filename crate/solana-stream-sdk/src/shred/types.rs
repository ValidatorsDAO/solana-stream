//! Core [`Shred`] enum wrapper and [`deshred`] entry reassembly.

use super::{
    code::ShredCode,
    data::ShredData,
    headers::{capacity, Payload},
    variant::{ShredType, ShredVariant},
    wire, ShredError, DATA_SHRED_PAYLOAD_SIZE, SIZE_OF_DATA_SHRED_HEADERS,
};
use bytes::Bytes;
use solana_hash::Hash;
use solana_pubkey::Pubkey;
use solana_signature::Signature;

/// A shred decoded and checked as `solana_ledger::shred::Shred::new_from_serialized_shred`
/// 4.4.1 does it, with the same variants (`ShredCode`, `ShredData`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Shred {
    ShredCode(ShredCode),
    ShredData(ShredData),
}

/// Forwards a method to the shred of either type, as `dispatch!` does in `shred.rs`.
macro_rules! dispatch {
    ($(#[$meta:meta])* pub fn $name:ident(&self) -> $out:ty) => {
        $(#[$meta])*
        pub fn $name(&self) -> $out {
            match self {
                Self::ShredCode(shred) => shred.$name(),
                Self::ShredData(shred) => shred.$name(),
            }
        }
    };
}

impl Shred {
    /// Decodes and checks a shred as `solana_ledger::shred::Shred::new_from_serialized_shred`
    /// 4.4.1 does: the variant byte picks the type, the bytes past the type's payload
    /// size (a repair nonce, padding) are dropped, and the shred has to pass
    /// [`Self::sanitize`]. The same bytes are accepted and rejected as there.
    ///
    /// The leader's signature is not checked: use [`Self::verify`] or
    /// [`wire::verify_shred`].
    pub fn new_from_serialized_shred(shred: impl Into<Vec<u8>>) -> Result<Self, ShredError> {
        Self::from_payload_bytes(Bytes::from(shred.into()))
    }

    pub(crate) fn from_payload_bytes(payload: Bytes) -> Result<Self, ShredError> {
        match wire::get_shred_variant(&payload)? {
            ShredVariant::MerkleCode { .. } => {
                Ok(Self::ShredCode(ShredCode::from_payload(payload)?))
            }
            ShredVariant::MerkleData { .. } => {
                Ok(Self::ShredData(ShredData::from_payload(payload)?))
            }
        }
    }

    dispatch!(
        /// The checks Agave's `Shred::sanitize` makes. A decoded shred has passed them.
        pub fn sanitize(&self) -> Result<(), ShredError>
    );
    dispatch!(
        /// The canonical payload.
        pub fn payload(&self) -> &Payload
    );
    dispatch!(pub fn slot(&self) -> u64);
    dispatch!(pub fn index(&self) -> u32);
    dispatch!(pub fn version(&self) -> u16);
    dispatch!(pub fn fec_set_index(&self) -> u32);
    dispatch!(
        /// The leader's signature over [`Self::merkle_root`].
        pub fn signature(&self) -> &Signature
    );
    dispatch!(pub fn variant(&self) -> ShredVariant);
    dispatch!(
        /// The Merkle root of the erasure batch, computed from this shred and its proof.
        pub fn merkle_root(&self) -> Result<Hash, ShredError>
    );
    dispatch!(
        /// The Merkle root of the previous erasure batch.
        pub fn chained_merkle_root(&self) -> Result<Hash, ShredError>
    );
    dispatch!(
        /// The retransmitter's signature of a resigned shred.
        pub fn retransmitter_signature(&self) -> Result<Signature, ShredError>
    );

    pub fn shred_type(&self) -> ShredType {
        ShredType::from(self.variant())
    }

    pub fn is_data(&self) -> bool {
        self.shred_type() == ShredType::Data
    }

    pub fn is_code(&self) -> bool {
        self.shred_type() == ShredType::Code
    }

    /// Number of Merkle proof entries.
    pub fn proof_size(&self) -> u8 {
        self.variant().proof_size()
    }

    /// The parent slot; [`ShredError::InvalidShredType`] for a coding shred.
    pub fn parent(&self) -> Result<u64, ShredError> {
        match self {
            Self::ShredCode(_) => Err(ShredError::InvalidShredType),
            Self::ShredData(shred) => shred.parent(),
        }
    }

    /// The entry bytes of a data shred; [`ShredError::InvalidShredType`] for a coding shred.
    pub fn data(&self) -> Result<&[u8], ShredError> {
        match self {
            Self::ShredCode(_) => Err(ShredError::InvalidShredType),
            Self::ShredData(shred) => shred.data(),
        }
    }

    /// `false` for a coding shred.
    pub fn last_in_slot(&self) -> bool {
        match self {
            Self::ShredCode(_) => false,
            Self::ShredData(shred) => shred.last_in_slot(),
        }
    }

    /// `false` for a coding shred.
    pub fn data_complete(&self) -> bool {
        match self {
            Self::ShredCode(_) => false,
            Self::ShredData(shred) => shred.data_complete(),
        }
    }

    /// Whether `leader` signed this shred's Merkle root (`Shred::verify` in `shred.rs`).
    /// `false` when the root cannot be computed from the shred's proof.
    #[must_use]
    pub fn verify(&self, leader: &Pubkey) -> bool {
        match self.merkle_root() {
            Ok(merkle_root) => self
                .signature()
                .verify(leader.as_ref(), merkle_root.as_ref()),
            Err(_) => false,
        }
    }
}

/// Joins the entry bytes of consecutive data shreds, as `Shredder::deshred` in
/// `solana-ledger` 4.4.1 `src/shredder.rs` does, with the same accept and reject rules
/// and the same bytes out:
///
/// - the shreds' indices are consecutive ([`ShredError::TooFewDataShards`] otherwise);
/// - only the last shred carries the data-complete flag (a shred after one that does is
///   [`ShredError::InvalidDeshredSet`]; no flag on the last is `TooFewDataShards`, as is
///   an empty list);
/// - each one is a data shred whose size field fits its payload;
/// - when the shreds carry no data at all, the result is 1083 zero bytes (the data
///   capacity of a proofless shred), which decodes as an empty entry list.
///
/// The shreds are serialized payloads, for example [`Shred::payload`]. Only the fields
/// above are read; a shred's other checks are [`Shred::new_from_serialized_shred`]'s.
pub fn deshred<I, T>(shreds: I) -> Result<Vec<u8>, ShredError>
where
    I: IntoIterator<Item = T>,
    T: AsRef<[u8]>,
{
    let (data, _, data_complete) = shreds.into_iter().try_fold(
        (Vec::<u8>::new(), None::<u32>, false),
        |(mut data, prev, data_complete), shred| {
            // Nothing may follow a data-complete shred.
            if data_complete {
                return Err(ShredError::InvalidDeshredSet);
            }
            let shred = shred.as_ref();
            // Indices have to be consecutive.
            let index =
                Some(wire::get_index(shred).ok_or(ShredError::InvalidPayloadSize(shred.len()))?);
            if let Some(prev) = prev {
                if prev.checked_add(1) != index {
                    return Err(ShredError::TooFewDataShards);
                }
            }
            data.extend_from_slice(wire::get_data(shred)?);
            let flags = wire::get_flags(shred)?;
            Ok((data, index, wire::is_data_complete(flags)))
        },
    )?;
    // The last shred has to complete the data.
    if !data_complete {
        return Err(ShredError::TooFewDataShards);
    }
    if data.is_empty() {
        // Agave returns a zeroed buffer so that it deserializes as an empty Vec<Entry>.
        let data_buffer_size = capacity(
            DATA_SHRED_PAYLOAD_SIZE,
            SIZE_OF_DATA_SHRED_HEADERS,
            0,
            false,
        )?;
        Ok(vec![0u8; data_buffer_size])
    } else {
        Ok(data)
    }
}
