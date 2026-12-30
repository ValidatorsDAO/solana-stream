//! Transaction format, carrier metadata, and O(1) signature extraction for Shreds QUIC v1.

use bytes::Bytes;
use solana_signature::Signature;
use solana_transaction::versioned::VersionedTransaction;

use super::ShredsQuicError;

/// Wire format of the delivered raw Solana transaction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShredsQuicTxFormat {
    /// Unversioned Legacy Solana transaction.
    Legacy,
    /// Versioned `V0` Solana transaction (`0x80` prefix with optional Address Lookup Tables).
    V0,
    /// Versioned SIMD-0385 `V1` Solana transaction (`0x81` prefix with trailing signatures).
    Simd0385V1,
}

impl ShredsQuicTxFormat {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Legacy => "legacy",
            Self::V0 => "v0",
            Self::Simd0385V1 => "v1",
        }
    }

    #[must_use]
    pub(super) const fn to_bits(self) -> u8 {
        match self {
            Self::Legacy => 0,
            Self::V0 => 1,
            Self::Simd0385V1 => 2,
        }
    }

    pub(super) const fn from_bits(bits: u8) -> Result<Self, &'static str> {
        match bits & 0x03 {
            0 => Ok(Self::Legacy),
            1 => Ok(Self::V0),
            2 => Ok(Self::Simd0385V1),
            _ => Err("unknown transaction format bits in Shreds QUIC header"),
        }
    }
}

/// Transport carrier through which a transaction frame arrived.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShredsQuicDelivery {
    /// Delivered in a single independent QUIC Datagram (`1 tx = 1 datagram`, `0 ms` HOL blocking).
    Datagram,
    /// Delivered on a dedicated unidirectional QUIC stream (oversized transaction fallback).
    UniStream,
}

impl ShredsQuicDelivery {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Datagram => "datagram",
            Self::UniStream => "uniStream",
        }
    }
}

/// One filter-matched Solana transaction received over Shreds QUIC.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShredsQuicTransaction {
    /// Solana slot number of the containing `PoH` entry.
    pub slot: u64,
    /// Zero-based entry index within the upstream `Vec<Entry>` batch.
    pub entry_index: u32,
    /// Zero-based transaction index within the entry.
    pub tx_index: u16,
    /// Detected transaction wire format (`Legacy`, `V0`, or SIMD-0385 `V1`).
    pub format: ShredsQuicTxFormat,
    /// Whether the transaction invokes the consensus `Vote1111...` program.
    pub is_vote: bool,
    /// Carrier used to deliver this transaction (`Datagram` vs `UniStream`).
    pub delivery: ShredsQuicDelivery,
    /// Zero-copy raw Solana transaction wire bytes (`Legacy`, `V0`, or `V1`).
    pub raw_tx: Bytes,
}

impl ShredsQuicTransaction {
    /// Extracts the primary 64-byte Ed25519 transaction signature in `O(1)` without
    /// deserializing the full message body.
    #[must_use]
    pub fn first_signature(&self) -> Option<[u8; 64]> {
        let bytes = self.raw_tx.as_ref();
        match self.format {
            ShredsQuicTxFormat::Legacy => {
                let (num_sigs, sig_offset) = read_short_u16(bytes)?;
                if num_sigs == 0 {
                    return None;
                }
                let msg_offset = sig_offset.checked_add(num_sigs.checked_mul(64)?)?;
                if (*bytes.get(msg_offset)? & 0x80) != 0 {
                    return None;
                }
                bytes[sig_offset..sig_offset + 64].try_into().ok()
            }
            ShredsQuicTxFormat::V0 => {
                let (num_sigs, sig_offset) = read_short_u16(bytes)?;
                if num_sigs == 0 {
                    return None;
                }
                let msg_offset = sig_offset.checked_add(num_sigs.checked_mul(64)?)?;
                if *bytes.get(msg_offset)? != 0x80 || bytes.get(msg_offset + 1).is_none() {
                    return None;
                }
                bytes[sig_offset..sig_offset + 64].try_into().ok()
            }
            ShredsQuicTxFormat::Simd0385V1 => {
                if bytes.first() != Some(&0x81) {
                    return None;
                }
                let num_sigs = usize::from(*bytes.get(1)?);
                if num_sigs == 0 {
                    return None;
                }
                let sig_bytes = num_sigs.checked_mul(64)?;
                let start = bytes.len().checked_sub(sig_bytes)?;
                if start < 42 {
                    return None;
                }
                bytes[start..start + 64].try_into().ok()
            }
        }
    }

    /// Returns the primary transaction signature as a [`solana_signature::Signature`].
    #[must_use]
    pub fn signature(&self) -> Option<Signature> {
        self.first_signature().map(Signature::from)
    }

    /// Returns the primary transaction signature encoded in base58.
    #[must_use]
    pub fn signature_bs58(&self) -> Option<String> {
        self.first_signature()
            .map(|sig| bs58::encode(sig).into_string())
    }

    /// Deserializes `raw_tx` into an Agave 4.5 [`VersionedTransaction`] (`Legacy`, `V0`, or `V1`).
    pub fn decode(&self) -> Result<VersionedTransaction, ShredsQuicError> {
        crate::decode_transaction(&self.raw_tx).map_err(|e| ShredsQuicError::Decode(e.to_string()))
    }
}

fn read_short_u16(buf: &[u8]) -> Option<(usize, usize)> {
    let mut val = 0usize;
    for i in 0..3 {
        let byte = *buf.get(i)?;
        if i == 2 && byte > 0x03 {
            return None;
        }
        val |= usize::from(byte & 0x7f) << (i * 7);
        if (byte & 0x80) == 0 {
            if i > 0 && byte == 0 {
                return None;
            }
            return Some((val, i + 1));
        }
    }
    None
}
