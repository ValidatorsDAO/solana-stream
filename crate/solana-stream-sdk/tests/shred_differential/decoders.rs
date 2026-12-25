//! What both decoders say about one input.

use solana_hash::Hash;
use solana_ledger::{
    shred::{self as agave, layout as agave_layout},
    sigverify_shreds::{self, LruCache, SlotPubkeys},
};
use solana_perf::packet::{bytes::Bytes, BytesPacket, Meta};
use solana_pubkey::Pubkey;
use solana_stream_sdk::shred::{wire, Shred, ShredError};
use std::sync::RwLock;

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

/// `bytes` as a received packet, for Agave's functions that take one.
pub fn packet(bytes: &[u8]) -> BytesPacket {
    let mut meta = Meta::default();
    meta.size = bytes.len();
    BytesPacket::new(Bytes::copy_from_slice(bytes), meta)
}

pub fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    bytes
        .get(at..at + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
}

/// The chained Merkle root where solana-ledger's layout puts it: after the headers and
/// the shred type's `capacity` (its own `get_chained_merkle_root` is crate-private).
pub fn agave_chained_merkle_root(bytes: &[u8]) -> Option<Hash> {
    let proof_size = bytes.get(64)? & 0x0F;
    let resigned = agave_layout::is_retransmitter_signed_variant(bytes).ok()?;
    let offset = match agave_layout::get_shred_type(bytes).ok()? {
        agave::ShredType::Data => {
            agave::SIZE_OF_DATA_SHRED_HEADERS
                + agave::ShredData::capacity(proof_size, resigned).ok()?
        }
        // SIZE_OF_CODING_SHRED_HEADERS is private in solana-ledger.
        agave::ShredType::Code => 89 + agave::ShredCode::capacity(proof_size, resigned).ok()?,
    };
    let root = bytes.get(offset..offset + 32)?;
    Some(Hash::new_from_array(root.try_into().unwrap()))
}

/// Agave's `sigverify_shreds::verify_shred_cpu` with `leader` as the slot's leader.
pub fn agave_verify_packet(bytes: &[u8], leader: &Pubkey) -> bool {
    let mut leaders = SlotPubkeys::default();
    if let Some(slot) = agave_layout::get_slot(bytes) {
        leaders.insert(slot, *leader);
    }
    let cache = RwLock::new(LruCache::new(16));
    sigverify_shreds::verify_shred_cpu(&packet(bytes), &leaders, &cache)
}

pub fn agave_packet(bytes: &[u8], leader: &Pubkey, other: &Pubkey) -> PacketView {
    let shred_type = agave_layout::get_shred_type(bytes).ok();
    PacketView {
        shred_len: agave_layout::get_shred(&packet(bytes)).map(<[u8]>::len),
        // get_signature, get_version, get_parent_offset and the coding header readers
        // are private in solana-ledger: the bytes where its layout puts them.
        signature: bytes.get(..64).map(<[u8]>::to_vec),
        slot: agave_layout::get_slot(bytes),
        index: agave_layout::get_index(bytes),
        version: le16(bytes, 77),
        fec_set_index: agave_layout::get_fec_set_index(bytes),
        shred_type: agave_layout::get_shred_type(bytes)
            .map(u8::from)
            .map_err(|e| agave_error(&e)),
        parent_offset: (shred_type == Some(agave::ShredType::Data))
            .then(|| le16(bytes, 83))
            .flatten(),
        flags: agave_layout::get_flags(bytes)
            .map(|flags| flags.bits())
            .map_err(|e| agave_error(&e)),
        coding_header: (shred_type == Some(agave::ShredType::Code))
            .then(|| Some((le16(bytes, 83)?, le16(bytes, 85)?, le16(bytes, 87)?)))
            .flatten(),
        merkle_root: agave_layout::get_merkle_root(bytes),
        chained_merkle_root: agave_chained_merkle_root(bytes),
        resigned: agave_layout::is_retransmitter_signed_variant(bytes).map_err(|e| agave_error(&e)),
        retransmitter_signature: agave_layout::get_retransmitter_signature(bytes)
            .map(|s| s.as_ref().to_vec())
            .map_err(|e| agave_error(&e)),
        verifies_leader: agave_verify_packet(bytes, leader),
        verifies_other: agave_verify_packet(bytes, other),
    }
}

pub fn sdk_packet(bytes: &[u8], leader: &Pubkey, other: &Pubkey) -> PacketView {
    PacketView {
        shred_len: wire::get_shred(bytes).map(<[u8]>::len),
        signature: wire::get_signature(bytes).map(|s| s.as_ref().to_vec()),
        slot: wire::get_slot(bytes),
        index: wire::get_index(bytes),
        version: wire::get_version(bytes),
        fec_set_index: wire::get_fec_set_index(bytes),
        shred_type: wire::get_shred_type(bytes)
            .map(|t| t as u8)
            .map_err(|e| sdk_error(&e)),
        parent_offset: wire::get_parent_offset(bytes),
        flags: wire::get_flags(bytes).map_err(|e| sdk_error(&e)),
        coding_header: wire::get_coding_header(bytes),
        merkle_root: wire::get_merkle_root(bytes),
        chained_merkle_root: wire::get_chained_merkle_root(bytes),
        resigned: wire::is_retransmitter_signed_variant(bytes).map_err(|e| sdk_error(&e)),
        retransmitter_signature: wire::get_retransmitter_signature(bytes)
            .map(|s| s.as_ref().to_vec())
            .map_err(|e| sdk_error(&e)),
        verifies_leader: wire::verify_shred(bytes, leader),
        verifies_other: wire::verify_shred(bytes, other),
    }
}

/// Tally of one comparison run.
#[derive(Default)]
pub struct Tally {
    pub inputs: usize,
    pub accepted: usize,
    pub rejected: usize,
    pub verified: usize,
}

impl Tally {
    pub fn add(&mut self, other: Tally) {
        self.inputs += other.inputs;
        self.accepted += other.accepted;
        self.rejected += other.rejected;
        self.verified += other.verified;
    }
}

/// Runs both decoders and the packet functions on `bytes` and asserts they agree.
pub fn compare(bytes: &[u8], leader: &Pubkey, other: &Pubkey, what: &dyn Fn() -> String) -> Tally {
    let agave = agave::Shred::new_from_serialized_shred(bytes.to_vec());
    let ours = Shred::new_from_serialized_shred(bytes);
    let mut tally = Tally {
        inputs: 1,
        ..Tally::default()
    };
    match (&agave, &ours) {
        (Ok(agave), Ok(ours)) => {
            let decoded = agave_decoded(agave, leader, other);
            assert_eq!(decoded, sdk_decoded(ours, leader, other), "{}", what());
            // The packet readers agree with Agave's decoded shred where it has them.
            assert_eq!(
                wire::get_chained_merkle_root(bytes),
                agave.chained_merkle_root().ok(),
                "{}",
                what()
            );
            assert_eq!(wire::get_data(bytes).ok(), agave.data().ok(), "{}", what());
            if let Shred::ShredCode(code) = ours {
                let raw = |offset: usize| u16::from_le_bytes([bytes[offset], bytes[offset + 1]]);
                assert_eq!(code.num_data_shreds(), raw(83), "{}", what());
                assert_eq!(code.num_coding_shreds(), raw(85), "{}", what());
                assert_eq!(code.position(), raw(87), "{}", what());
                assert_eq!(
                    code.first_coding_index(),
                    code.index().checked_sub(u32::from(raw(87))),
                    "{}",
                    what()
                );
            }
            tally.accepted += 1;
            tally.verified += usize::from(decoded.verifies_leader);
        }
        (Err(agave), Err(ours)) => {
            assert_eq!(agave_error(agave), sdk_error(ours), "{}", what());
            tally.rejected += 1;
        }
        (agave, ours) => panic!(
            "decoders disagree on {}: agave {:?}, sdk {:?}",
            what(),
            agave.as_ref().map(|_| ()),
            ours.as_ref().map(|_| ())
        ),
    }
    assert_eq!(
        agave_packet(bytes, leader, other),
        sdk_packet(bytes, leader, other),
        "packet functions disagree on {}",
        what()
    );
    tally
}

// ---------------------------------------------------------------------------------------
// Shreds made by Agave's Shredder.
