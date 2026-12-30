//! What both decoders say about one input.

use solana_hash::Hash;
use solana_ledger::shred::{self as agave, layout as agave_layout};
use solana_pubkey::Pubkey;
use solana_stream_sdk::shred::{Shred, ShredError};

/// An error both sides can be compared on: its message, which the SDK keeps equal to
/// Agave's, except the two errors whose message differs by design (see `ShredError`).
pub fn agave_error(error: &agave::Error) -> String {
    match error {
        agave::Error::WincodeRead(_) => "TruncatedHeaders".to_string(),
        agave::Error::InvalidErasureShardIndex(_) => "InvalidErasureShardIndex".to_string(),
        error => error.to_string(),
    }
}

pub fn sdk_error(error: &ShredError) -> String {
    match error {
        ShredError::TruncatedHeaders(_) => "TruncatedHeaders".to_string(),
        ShredError::InvalidErasureShardIndex => "InvalidErasureShardIndex".to_string(),
        error => error.to_string(),
    }
}

/// A decoded shred, as far as either decoder exposes it.
#[derive(Debug, PartialEq)]
pub struct Decoded {
    pub slot: u64,
    pub index: u32,
    pub version: u16,
    pub fec_set_index: u32,
    pub signature: Vec<u8>,
    pub shred_type: u8,
    pub is_data: bool,
    pub is_code: bool,
    pub last_in_slot: bool,
    pub data_complete: bool,
    pub payload: Vec<u8>,
    pub parent: Result<u64, String>,
    pub data: Result<Vec<u8>, String>,
    pub proof_size: u8,
    /// The variant byte as the decoder re-encodes it, and its resigned bit.
    pub variant_byte: u8,
    pub resigned: bool,
    /// Data shreds only: the flags byte and its reference tick.
    pub flags: Option<u8>,
    pub reference_tick: Option<u8>,
    pub sanitize: Result<(), String>,
    pub merkle_root: Result<Hash, String>,
    pub chained_merkle_root: Result<Hash, String>,
    pub retransmitter_signature: Result<Vec<u8>, String>,
    pub verifies_leader: bool,
    pub verifies_other: bool,
}

pub fn agave_decoded(shred: &agave::Shred, leader: &Pubkey, other: &Pubkey) -> Decoded {
    Decoded {
        slot: shred.slot(),
        index: shred.index(),
        version: shred.version(),
        fec_set_index: shred.fec_set_index(),
        signature: shred.signature().as_ref().to_vec(),
        shred_type: u8::from(shred.shred_type()),
        is_data: shred.is_data(),
        is_code: shred.is_code(),
        last_in_slot: shred.last_in_slot(),
        data_complete: shred.data_complete(),
        payload: shred.payload().to_vec(),
        parent: shred.parent().map_err(|e| agave_error(&e)),
        data: shred
            .data()
            .map(<[u8]>::to_vec)
            .map_err(|e| agave_error(&e)),
        proof_size: shred
            .proof_size()
            .expect("a decoded shred has a proof size"),

        // solana-ledger's ShredVariant is private: the byte it decoded.
        variant_byte: shred.payload()[64],
        resigned: agave_layout::is_retransmitter_signed_variant(shred.payload()).unwrap(),
        flags: shred
            .is_data()
            .then(|| agave_layout::get_flags(shred.payload()).unwrap().bits()),

        // ShredData::reference_tick is test-only in solana-ledger: its mask on its flags.
        reference_tick: shred.is_data().then(|| {
            (agave_layout::get_flags(shred.payload()).unwrap()
                & agave::ShredFlags::SHRED_TICK_REFERENCE_MASK)
                .bits()
        }),
        sanitize: shred.sanitize().map_err(|e| agave_error(&e)),
        merkle_root: shred.merkle_root().map_err(|e| agave_error(&e)),
        chained_merkle_root: shred.chained_merkle_root().map_err(|e| agave_error(&e)),

        // `Shred::retransmitter_signature` is crate-private in solana-ledger.
        retransmitter_signature: agave_layout::get_retransmitter_signature(shred.payload())
            .map(|s| s.as_ref().to_vec())
            .map_err(|e| agave_error(&e)),
        verifies_leader: shred.verify(leader),
        verifies_other: shred.verify(other),
    }
}

pub fn sdk_decoded(shred: &Shred, leader: &Pubkey, other: &Pubkey) -> Decoded {
    Decoded {
        slot: shred.slot(),
        index: shred.index(),
        version: shred.version(),
        fec_set_index: shred.fec_set_index(),
        signature: shred.signature().as_ref().to_vec(),
        shred_type: shred.shred_type() as u8,
        is_data: shred.is_data(),
        is_code: shred.is_code(),
        last_in_slot: shred.last_in_slot(),
        data_complete: shred.data_complete(),
        payload: shred.payload().to_vec(),
        parent: shred.parent().map_err(|e| sdk_error(&e)),
        data: shred.data().map(<[u8]>::to_vec).map_err(|e| sdk_error(&e)),
        proof_size: shred.proof_size(),
        variant_byte: u8::from(shred.variant()),
        resigned: shred.variant().resigned(),
        flags: match shred {
            Shred::ShredData(data) => Some(data.flags()),
            Shred::ShredCode(_) => None,
        },
        reference_tick: match shred {
            Shred::ShredData(data) => Some(data.reference_tick()),
            Shred::ShredCode(_) => None,
        },
        sanitize: shred.sanitize().map_err(|e| sdk_error(&e)),
        merkle_root: shred.merkle_root().map_err(|e| sdk_error(&e)),
        chained_merkle_root: shred.chained_merkle_root().map_err(|e| sdk_error(&e)),
        retransmitter_signature: shred
            .retransmitter_signature()
            .map(|s| s.as_ref().to_vec())
            .map_err(|e| sdk_error(&e)),
        verifies_leader: shred.verify(leader),
        verifies_other: shred.verify(other),
    }
}

/// What the packet-level functions say, which run before a shred is decoded (Agave's
/// signature check is one of them).
#[derive(Debug, PartialEq)]
pub struct PacketView {
    pub shred_len: Option<usize>,
    pub signature: Option<Vec<u8>>,
    pub slot: Option<u64>,
    pub index: Option<u32>,
    pub version: Option<u16>,
    pub fec_set_index: Option<u32>,
    pub shred_type: Result<u8, String>,
    pub parent_offset: Option<u16>,
    pub flags: Result<u8, String>,
    pub coding_header: Option<(u16, u16, u16)>,
    pub merkle_root: Option<Hash>,
    pub chained_merkle_root: Option<Hash>,
    pub resigned: Result<bool, String>,
    pub retransmitter_signature: Result<Vec<u8>, String>,
    pub verifies_leader: bool,
    pub verifies_other: bool,
}
