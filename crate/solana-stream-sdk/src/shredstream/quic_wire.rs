//! Wire framing for Shreds QUIC v1 (`ALPN = b"erpc-shreds-quic-v1"`).

use bytes::{BufMut, Bytes, BytesMut};
use thiserror::Error;

mod tx;

pub use tx::{ShredsQuicDelivery, ShredsQuicTransaction, ShredsQuicTxFormat};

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
    /// Failed to deserialize `raw_tx` into a Solana [`solana_transaction::versioned::VersionedTransaction`].
    #[error("Shreds QUIC transaction decode error: {0}")]
    Decode(String),
}

/// Server acknowledgment returned on the control bidirectional stream.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShredsQuicSubscribeAck {
    /// Whether consensus vote transactions are excluded on the server.
    pub vote_excluded: bool,
    /// Server-reported maximum QUIC Datagram payload size in bytes (`0` if unavailable).
    pub max_datagram_payload: u16,
}

/// Parsed 18-byte Shreds QUIC v1 transaction frame header.
struct FrameHeader {
    slot: u64,
    entry_index: u32,
    tx_index: u16,
    format: ShredsQuicTxFormat,
    is_vote: bool,
    tx_len: usize,
}

/// Validates a fixed 18-byte header and returns the declared payload byte length.
pub(super) fn parse_frame_tx_len(
    header: &[u8; FRAME_HEADER_BYTES],
) -> Result<usize, ShredsQuicError> {
    if header[0] != FRAME_WIRE_VERSION {
        return Err(ShredsQuicError::WireFormat(format!(
            "unsupported Shreds QUIC frame version {}",
            header[0]
        )));
    }
    ShredsQuicTxFormat::from_bits(header[1])
        .map_err(|e| ShredsQuicError::WireFormat(e.to_owned()))?;
    let tx_len = usize::from(u16::from_le_bytes([header[16], header[17]]));
    if tx_len == 0 || tx_len > MAX_TX_PAYLOAD_BYTES {
        return Err(ShredsQuicError::WireFormat(format!(
            "frame payload length {tx_len} outside 1..={MAX_TX_PAYLOAD_BYTES}"
        )));
    }
    Ok(tx_len)
}

fn parse_frame_header(frame: &[u8]) -> Result<FrameHeader, ShredsQuicError> {
    let header: &[u8; FRAME_HEADER_BYTES] = frame
        .get(..FRAME_HEADER_BYTES)
        .and_then(|slice| slice.try_into().ok())
        .ok_or_else(|| {
            ShredsQuicError::WireFormat(format!(
                "transaction frame shorter than {FRAME_HEADER_BYTES} bytes ({})",
                frame.len()
            ))
        })?;
    if header[0] != FRAME_WIRE_VERSION {
        return Err(ShredsQuicError::WireFormat(format!(
            "unsupported Shreds QUIC frame version {}",
            header[0]
        )));
    }
    let flags = header[1];
    let format = ShredsQuicTxFormat::from_bits(flags)
        .map_err(|e| ShredsQuicError::WireFormat(e.to_owned()))?;
    let tx_len = usize::from(u16::from_le_bytes([header[16], header[17]]));
    if tx_len == 0 || tx_len > MAX_TX_PAYLOAD_BYTES || frame.len() != FRAME_HEADER_BYTES + tx_len {
        return Err(ShredsQuicError::WireFormat(format!(
            "frame payload length invalid or mismatched: header tx_len={tx_len}, actual={}",
            frame.len() - FRAME_HEADER_BYTES
        )));
    }
    Ok(FrameHeader {
        slot: u64::from_le_bytes(header[2..10].try_into().expect("8 bytes")),
        entry_index: u32::from_le_bytes(header[10..14].try_into().expect("4 bytes")),
        tx_index: u16::from_le_bytes(header[14..16].try_into().expect("2 bytes")),
        format,
        is_vote: (flags & 0x04) != 0,
        tx_len,
    })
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
            "serialized filter protobuf ({} bytes) exceeds {MAX_CONTROL_PROTO_LEN} bytes",
            proto.len()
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
    let header = parse_frame_header(frame)?;
    Ok(ShredsQuicTransaction {
        slot: header.slot,
        entry_index: header.entry_index,
        tx_index: header.tx_index,
        format: header.format,
        is_vote: header.is_vote,
        delivery,
        raw_tx: frame.slice(FRAME_HEADER_BYTES..FRAME_HEADER_BYTES + header.tx_len),
    })
}

/// Zero-copy decode consuming an owned [`Bytes`] buffer without bumping its atomic refcount.
pub fn decode_tx_frame_owned(
    mut frame: Bytes,
    delivery: ShredsQuicDelivery,
) -> Result<ShredsQuicTransaction, ShredsQuicError> {
    let header = parse_frame_header(&frame)?;
    let raw_tx = frame.split_off(FRAME_HEADER_BYTES);
    Ok(ShredsQuicTransaction {
        slot: header.slot,
        entry_index: header.entry_index,
        tx_index: header.tx_index,
        format: header.format,
        is_vote: header.is_vote,
        delivery,
        raw_tx,
    })
}
