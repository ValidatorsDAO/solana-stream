//! Wire framing for Shreds QUIC v1 (`ALPN = b"erpc-shreds-quic-v1"`).

use bytes::{BufMut, Bytes, BytesMut};
use solana_signature::Signature;
use solana_transaction::versioned::VersionedTransaction;
use thiserror::Error;

/// TLS 1.3 ALPN identifier negotiated by Shreds QUIC v1 endpoints.
pub const SHREDS_QUIC_ALPN: &[u8] = b"erpc-shreds-quic-v1";

/// Default UDP port served by ERPC Shreds QUIC endpoints.
pub const SHREDS_QUIC_DEFAULT_PORT: u16 = 443;

/// 4-byte magic prefix of the client control request on the initial bidirectional stream.
pub const CONTROL_MAGIC: [u8; 4] = *b"SQ01";

/// 4-byte magic prefix of the server control acknowledgment.
pub const ACK_MAGIC: [u8; 4] = *b"SQA1";

/// Fixed byte length of each transaction frame header (`18` bytes).
pub const FRAME_HEADER_BYTES: usize = 18;

/// Wire version tag carried in byte `0` of every transaction frame.
pub const FRAME_WIRE_VERSION: u8 = 1;

/// Maximum serialized `SubscribeEntriesRequest` protobuf size accepted on the control stream.
pub const MAX_CONTROL_PROTO_LEN: usize = 48 * 1024;

/// Maximum raw Solana transaction payload carried on a unidirectional fallback stream.
pub const MAX_TX_PAYLOAD_BYTES: usize = 16_384;

const MAX_AUTH_TOKEN_LEN: usize = 512;
const CTRL_FLAG_HAS_TOKEN: u8 = 0x01;
const CTRL_FLAG_EXPLICIT_FILTER: u8 = 0x02;

/// Errors returned by Shreds QUIC wire framing, connection setup, and stream reads.
#[derive(Debug, Error)]
pub enum ShredsQuicError {
    /// Invalid client configuration, endpoint string, or filter parameter.
    #[error("invalid Shreds QUIC configuration: {0}")]
    InvalidConfig(String),
    /// Malformed control acknowledgment or transaction frame received on the wire.
    #[error("malformed Shreds QUIC wire frame: {0}")]
    WireFormat(String),
    /// Server rejected the subscription request with a gRPC-aligned status code and reason.
    #[error("Shreds QUIC subscription rejected (code {status}): {message}")]
    Rejected {
        /// Status code (`3` = invalid argument, `7` = permission denied, `8` = resource exhausted).
        status: u8,
        /// Server diagnostic message.
        message: String,
    },
    /// Underlying QUIC handshake, DNS lookup, stream, or datagram error.
    #[error("Shreds QUIC transport error: {0}")]
    Transport(String),
    /// Failed to deserialize `raw_tx` into a Solana [`VersionedTransaction`].
    #[error("Shreds QUIC transaction decode error: {0}")]
    Decode(String),
}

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
    const fn to_bits(self) -> u8 {
        match self {
            Self::Legacy => 0,
            Self::V0 => 1,
            Self::Simd0385V1 => 2,
        }
    }

    const fn from_bits(bits: u8) -> Result<Self, &'static str> {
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
        crate::decode_transaction(&self.raw_tx)
            .map_err(|e| ShredsQuicError::Decode(e.to_string()))
    }
}

/// Server acknowledgment returned on the control bidirectional stream.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShredsQuicSubscribeAck {
    /// Whether consensus vote transactions are excluded on the server.
    pub vote_excluded: bool,
    /// Server-reported maximum QUIC Datagram payload size in bytes (`0` if unavailable).
    pub max_datagram_payload: u16,
}

/// Encodes a Shreds QUIC v1 control request (`SQ01` header + optional token + optional protobuf).
pub fn encode_control_request(
    auth_token: Option<&str>,
    filter_proto: Option<&[u8]>,
) -> Result<Bytes, ShredsQuicError> {
    let token_bytes = auth_token.unwrap_or("").as_bytes();
    if token_bytes.len() > MAX_AUTH_TOKEN_LEN {
        return Err(ShredsQuicError::InvalidConfig(format!(
            "auth token exceeds {MAX_AUTH_TOKEN_LEN} bytes"
        )));
    }
    let proto = filter_proto.unwrap_or(&[]);
    if proto.len() > MAX_CONTROL_PROTO_LEN {
        return Err(ShredsQuicError::InvalidConfig(format!(
            "filter protobuf exceeds {MAX_CONTROL_PROTO_LEN} bytes"
        )));
    }
    let mut flags = 0u8;
    if !token_bytes.is_empty() {
        flags |= CTRL_FLAG_HAS_TOKEN;
    }
    if filter_proto.is_some() {
        flags |= CTRL_FLAG_EXPLICIT_FILTER;
    }
    let mut out = BytesMut::with_capacity(14 + token_bytes.len() + proto.len());
    out.put_slice(&CONTROL_MAGIC);
    out.put_u8(flags);
    out.put_slice(&[0u8; 3]);
    out.put_u16_le(u16::try_from(token_bytes.len()).unwrap_or(u16::MAX));
    out.put_u32_le(u32::try_from(proto.len()).unwrap_or(u32::MAX));
    out.put_slice(token_bytes);
    out.put_slice(proto);
    Ok(out.freeze())
}

/// Decodes a `SQA1` server control acknowledgment.
pub fn decode_control_ack(buf: &[u8]) -> Result<ShredsQuicSubscribeAck, ShredsQuicError> {
    if buf.len() < 10 {
        return Err(ShredsQuicError::WireFormat(
            "truncated Shreds QUIC control ack (< 10 bytes)".to_owned(),
        ));
    }
    if buf[0..4] != ACK_MAGIC {
        return Err(ShredsQuicError::WireFormat(
            "invalid Shreds QUIC control ack magic".to_owned(),
        ));
    }
    let status = buf[4];
    let vote_excluded = buf[5] != 0;
    let max_datagram_payload = u16::from_le_bytes([buf[6], buf[7]]);
    let msg_len = usize::from(u16::from_le_bytes([buf[8], buf[9]]));
    if buf.len() < 10 + msg_len {
        return Err(ShredsQuicError::WireFormat(
            "truncated Shreds QUIC control ack message".to_owned(),
        ));
    }
    if status != 0 {
        let message = String::from_utf8_lossy(&buf[10..10 + msg_len]).into_owned();
        return Err(ShredsQuicError::Rejected { status, message });
    }
    Ok(ShredsQuicSubscribeAck {
        vote_excluded,
        max_datagram_payload,
    })
}

/// Encodes one matched Solana transaction into an 18-byte Shreds QUIC v1 frame.
pub fn encode_tx_frame(
    slot: u64,
    entry_index: u32,
    tx_index: u16,
    format: ShredsQuicTxFormat,
    is_vote: bool,
    delivery: ShredsQuicDelivery,
    raw_tx: &[u8],
) -> Result<Bytes, ShredsQuicError> {
    if raw_tx.is_empty() || raw_tx.len() > MAX_TX_PAYLOAD_BYTES {
        return Err(ShredsQuicError::WireFormat(format!(
            "transaction payload length {} outside 1..={MAX_TX_PAYLOAD_BYTES}",
            raw_tx.len()
        )));
    }
    let tx_len = u16::try_from(raw_tx.len())
        .map_err(|_| ShredsQuicError::WireFormat("tx length overflows u16".to_owned()))?;
    let mut flags = format.to_bits();
    if is_vote {
        flags |= 0x04;
    }
    if delivery == ShredsQuicDelivery::UniStream {
        flags |= 0x08;
    }
    let mut out = BytesMut::with_capacity(FRAME_HEADER_BYTES + raw_tx.len());
    out.put_u8(FRAME_WIRE_VERSION);
    out.put_u8(flags);
    out.put_u64_le(slot);
    out.put_u32_le(entry_index);
    out.put_u16_le(tx_index);
    out.put_u16_le(tx_len);
    out.put_slice(raw_tx);
    Ok(out.freeze())
}

/// Zero-copy decode of an 18-byte Shreds QUIC v1 transaction frame.
pub fn decode_tx_frame(
    frame: &Bytes,
    delivery: ShredsQuicDelivery,
) -> Result<ShredsQuicTransaction, ShredsQuicError> {
    if frame.len() < FRAME_HEADER_BYTES {
        return Err(ShredsQuicError::WireFormat(format!(
            "transaction frame shorter than {FRAME_HEADER_BYTES} bytes ({})",
            frame.len()
        )));
    }
    if frame[0] != FRAME_WIRE_VERSION {
        return Err(ShredsQuicError::WireFormat(format!(
            "unsupported Shreds QUIC frame version {}",
            frame[0]
        )));
    }
    let flags = frame[1];
    let format = ShredsQuicTxFormat::from_bits(flags)
        .map_err(|e| ShredsQuicError::WireFormat(e.to_owned()))?;
    let is_vote = (flags & 0x04) != 0;
    let slot = u64::from_le_bytes([
        frame[2], frame[3], frame[4], frame[5], frame[6], frame[7], frame[8], frame[9],
    ]);
    let entry_index = u32::from_le_bytes([frame[10], frame[11], frame[12], frame[13]]);
    let tx_index = u16::from_le_bytes([frame[14], frame[15]]);
    let tx_len = usize::from(u16::from_le_bytes([frame[16], frame[17]]));
    if tx_len == 0 || tx_len > MAX_TX_PAYLOAD_BYTES || frame.len() != FRAME_HEADER_BYTES + tx_len {
        return Err(ShredsQuicError::WireFormat(format!(
            "frame payload length invalid or mismatched: header tx_len={tx_len}, actual={}",
            frame.len() - FRAME_HEADER_BYTES
        )));
    }
    Ok(ShredsQuicTransaction {
        slot,
        entry_index,
        tx_index,
        format,
        is_vote,
        delivery,
        raw_tx: frame.slice(FRAME_HEADER_BYTES..FRAME_HEADER_BYTES + tx_len),
    })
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
