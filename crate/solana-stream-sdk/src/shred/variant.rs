//! The byte that says what kind of shred this is.

use super::ShredError;

/// Data or coding shred, with Agave's byte values (`ShredType` in `shred.rs`).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(u8)]
pub enum ShredType {
    Data = 0b1010_0101,
    Code = 0b0101_1010,
}

/// The variant byte: data or code, the number of Merkle proof entries (low four bits)
/// and whether a retransmitter signature follows the proof (`ShredVariant` in
/// `shred.rs`):
///
/// | byte          | variant                 |
/// |---------------|-------------------------|
/// | `0b0110_????` | Merkle code             |
/// | `0b0111_????` | Merkle code, resigned   |
/// | `0b1001_????` | Merkle data             |
/// | `0b1011_????` | Merkle data, resigned   |
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ShredVariant {
    MerkleCode { proof_size: u8, resigned: bool },
    MerkleData { proof_size: u8, resigned: bool },
}

impl ShredVariant {
    /// Number of Merkle proof entries.
    pub fn proof_size(self) -> u8 {
        match self {
            Self::MerkleCode { proof_size, .. } | Self::MerkleData { proof_size, .. } => proof_size,
        }
    }

    /// Whether a retransmitter signature follows the Merkle proof.
    pub fn resigned(self) -> bool {
        match self {
            Self::MerkleCode { resigned, .. } | Self::MerkleData { resigned, .. } => resigned,
        }
    }
}

impl From<ShredVariant> for ShredType {
    fn from(variant: ShredVariant) -> Self {
        match variant {
            ShredVariant::MerkleCode { .. } => ShredType::Code,
            ShredVariant::MerkleData { .. } => ShredType::Data,
        }
    }
}

impl From<ShredVariant> for u8 {
    fn from(variant: ShredVariant) -> u8 {
        match variant {
            ShredVariant::MerkleCode {
                proof_size,
                resigned: false,
            } => proof_size | 0x60,
            ShredVariant::MerkleCode {
                proof_size,
                resigned: true,
            } => proof_size | 0x70,
            ShredVariant::MerkleData {
                proof_size,
                resigned: false,
            } => proof_size | 0x90,
            ShredVariant::MerkleData {
                proof_size,
                resigned: true,
            } => proof_size | 0xb0,
        }
    }
}

/// `TryFrom<u8> for ShredVariant` in `shred.rs`. The legacy bytes Agave names first
/// (`ShredType::Code`, `0x5a`, and `ShredType::Data`, `0xa5`) have high nibbles `0x5`
/// and `0xa`, so they fail the match below as they fail Agave's explicit check.
impl TryFrom<u8> for ShredVariant {
    type Error = ShredError;

    fn try_from(byte: u8) -> Result<Self, ShredError> {
        let proof_size = byte & 0x0F;
        match byte & 0xF0 {
            0x60 => Ok(Self::MerkleCode {
                proof_size,
                resigned: false,
            }),
            0x70 => Ok(Self::MerkleCode {
                proof_size,
                resigned: true,
            }),
            0x90 => Ok(Self::MerkleData {
                proof_size,
                resigned: false,
            }),
            0xb0 => Ok(Self::MerkleData {
                proof_size,
                resigned: true,
            }),
            _ => Err(ShredError::InvalidShredVariant),
        }
    }
}
