//! Shreds that were changed, and bytes that never were a shred.

use super::{
    decoders::{agave_verify_packet, compare, Tally},
    inputs::{batches, sample, Rng},
};
use solana_ledger::shred::{layout as agave_layout, Shredder};
use solana_signer::Signer;
use solana_stream_sdk::shred::{self as sdk, wire, Shred};

#[test]
fn corrupted_bytes_are_judged_identically() {
    let batches = batches();
    let picked = sample(batches);
    let other = Rng(0x5eed_0102).keypair().pubkey();
    let mut tally = Tally::default();
    for (batch, shred) in &picked {
        let leader = batch.leader.pubkey();
        let base = shred.payload().to_vec();
        let header_len = if shred.is_data() { 88 } else { 89 };
        // Every header byte, several ways.
        for offset in 0..header_len {
            let original = base[offset];
            let mut values = vec![
                original ^ 0x01,
                original ^ 0x80,
                original ^ 0xFF,
                0x00,
                0xFF,
            ];
            values.sort_unstable();
            values.dedup();
            for value in values {
                let mut bytes = base.clone();
                bytes[offset] = value;
                tally.add(compare(&bytes, &leader, &other, &|| {
                    format!("{}: header byte {offset} = {value:#04x}", batch.label)
                }));
            }
        }
        // Every byte after the headers: data or erasure shard, chained root, proof,
        // retransmitter signature. Most break the Merkle root, some only the signature.
        for offset in header_len..base.len() {
            let mut bytes = base.clone();
            bytes[offset] ^= 0x01;
            tally.add(compare(&bytes, &leader, &other, &|| {
                format!("{}: byte {offset} flipped", batch.label)
            }));
        }
        // An all-zero signature: on the shred as made, and on shreds whose Merkle root
        // cannot be computed (a data shred's index below its FEC set index; a coding
        // shred's position past every proof), where only the root check stands between
        // the signature and acceptance.
        let mut no_root = base.clone();
        if shred.is_data() {
            let index = u32::from_le_bytes(base[73..77].try_into().unwrap());
            no_root[79..83].copy_from_slice(&(index + 1).to_le_bytes());
        } else {
            no_root[87..89].copy_from_slice(&u16::MAX.to_le_bytes());
        }
        for (which, mut bytes) in [("as made", base.clone()), ("without a root", no_root)] {
            bytes[..64].fill(0);
            tally.add(compare(&bytes, &leader, &other, &|| {
                format!("{}: all-zero signature, {which}", batch.label)
            }));
        }
        // A resigned shred's retransmitter signature is outside the signed leaf, so anyone
        // can write it. Forged content with the leader's signature copied there too must
        // still fail: neither side may take the two regions agreeing for a valid signature.
        if agave_layout::is_retransmitter_signed_variant(&base).unwrap() {
            let mut bytes = base.clone();
            bytes[header_len] ^= 0x01;
            let end = bytes.len();
            let signature = bytes[..64].to_vec();
            bytes[end - 64..].copy_from_slice(&signature);
            assert_eq!(
                agave_layout::get_retransmitter_signature(&bytes)
                    .unwrap()
                    .as_ref(),
                &signature[..]
            );
            assert!(!agave_verify_packet(&bytes, &leader), "{}", batch.label);
            assert!(!wire::verify_shred(&bytes, &leader), "{}", batch.label);
            assert!(
                !Shred::new_from_serialized_shred(bytes.as_slice())
                    .is_ok_and(|s| s.verify(&leader)),
                "{}",
                batch.label
            );
            tally.add(compare(&bytes, &leader, &other, &|| {
                format!(
                    "{}: content changed, leader signature copied over the retransmitter's",
                    batch.label
                )
            }));
        }
        // Every value of the variant byte.
        for value in 0..=u8::MAX {
            let mut bytes = base.clone();
            bytes[64] = value;
            tally.add(compare(&bytes, &leader, &other, &|| {
                format!("{}: variant {value:#04x}", batch.label)
            }));
        }
        // Every truncation, and bytes past the payload up to a full packet and beyond.
        for len in 0..base.len() {
            tally.add(compare(&base[..len], &leader, &other, &|| {
                format!("{}: cut to {len}", batch.label)
            }));
        }
        for extra in 1..=(solana_packet::PACKET_DATA_SIZE + 16 - base.len()) {
            let mut bytes = base.clone();
            bytes.extend((0..extra).map(|i| i as u8));
            tally.add(compare(&bytes, &leader, &other, &|| {
                format!("{}: {extra} bytes appended", batch.label)
            }));
        }
    }
    println!(
        "corruptions: {} base shreds, {} inputs compared ({} accepted, {} rejected; {} verify)",
        picked.len(),
        tally.inputs,
        tally.accepted,
        tally.rejected,
        tally.verified
    );
    assert!(picked.len() >= 8, "sample covers the kinds of shreds");
    assert!(tally.accepted > 1_000 && tally.rejected > 1_000);
}

/// The fields `sanitize` checks, at and around each limit, alone and in pairs.
#[test]
fn header_fields_at_their_limits_are_judged_identically() {
    let batches = batches();
    let other = Rng(0x5eed_0103).keypair().pubkey();
    let mut tally = Tally::default();
    let set_u16 = |b: &mut Vec<u8>, o: usize, v: u16| b[o..o + 2].copy_from_slice(&v.to_le_bytes());
    let set_u32 = |b: &mut Vec<u8>, o: usize, v: u32| b[o..o + 4].copy_from_slice(&v.to_le_bytes());
    let set_u64 = |b: &mut Vec<u8>, o: usize, v: u64| b[o..o + 8].copy_from_slice(&v.to_le_bytes());
    let indices = [
        0u32,
        1,
        31,
        32,
        63,
        64,
        1_000,
        32_703,
        32_735,
        32_767,
        32_768,
        32_769,
        u32::MAX,
    ];
    let counts = [
        0u16,
        1,
        2,
        31,
        32,
        33,
        64,
        255,
        256,
        257,
        32_767,
        32_768,
        u16::MAX,
    ];
    let slots = [0u64, 1, 2, 64, 65_535, 65_536, u64::MAX];
    for batch in batches.iter().take(40) {
        let leader = batch.leader.pubkey();
        for shred in [
            batch.shreds.iter().find(|s| s.is_data()),
            batch.shreds.iter().find(|s| s.is_code()),
        ]
        .into_iter()
        .flatten()
        {
            let base = shred.payload().to_vec();
            let label = |what: String| format!("{}: {what}", batch.label);
            for &index in &indices {
                for &fec_set_index in &indices {
                    let mut b = base.clone();
                    set_u32(&mut b, 73, index);
                    set_u32(&mut b, 79, fec_set_index);
                    tally.add(compare(&b, &leader, &other, &|| {
                        label(format!("index {index} fec_set_index {fec_set_index}"))
                    }));
                }
            }
            for &slot in &slots {
                for parent_offset in [0u16, 1, 2, 64, u16::MAX] {
                    let mut b = base.clone();
                    set_u64(&mut b, 65, slot);
                    set_u16(&mut b, 83, parent_offset);
                    tally.add(compare(&b, &leader, &other, &|| {
                        label(format!("slot {slot} parent_offset {parent_offset}"))
                    }));
                }
            }
            if shred.is_data() {
                for flags in 0..=u8::MAX {
                    let mut b = base.clone();
                    b[85] = flags;
                    tally.add(compare(&b, &leader, &other, &|| {
                        label(format!("flags {flags:#010b}"))
                    }));
                }
                for size in (0..=1_210u16).chain([u16::MAX - 1, u16::MAX]) {
                    let mut b = base.clone();
                    set_u16(&mut b, 86, size);
                    tally.add(compare(&b, &leader, &other, &|| {
                        label(format!("size {size}"))
                    }));
                }
            } else {
                for &num_data in &counts {
                    for &num_coding in &counts {
                        let mut b = base.clone();
                        set_u16(&mut b, 83, num_data);
                        set_u16(&mut b, 85, num_coding);
                        tally.add(compare(&b, &leader, &other, &|| {
                            label(format!("num_data {num_data} num_coding {num_coding}"))
                        }));
                    }
                }
                for &position in &counts {
                    for &index in &indices {
                        let mut b = base.clone();
                        set_u16(&mut b, 87, position);
                        set_u32(&mut b, 73, index);
                        tally.add(compare(&b, &leader, &other, &|| {
                            label(format!("position {position} index {index}"))
                        }));
                    }
                }
            }
        }
    }
    println!(
        "header limits: {} inputs compared ({} accepted, {} rejected)",
        tally.inputs, tally.accepted, tally.rejected
    );
    assert!(tally.accepted > 1_000 && tally.rejected > 10_000);
}

/// Random bytes, most of them shaped like a shred: the decoder, the packet functions
/// and deshred must not panic, and must judge each input as Agave does.
#[test]
fn random_bytes_never_panic_and_are_judged_identically() {
    const ROUNDS: usize = 30_000;
    let mut rng = Rng(0x5eed_0004);
    let leader = rng.keypair();
    let other = rng.keypair().pubkey();
    let variants = [
        0x66u8, 0x76, 0x96, 0xb6, 0x60, 0x7f, 0x90, 0xbf, 0x5a, 0xa5, 0x00, 0xff,
    ];
    let lengths = [
        0usize, 1, 63, 64, 65, 72, 73, 76, 77, 82, 83, 84, 87, 88, 89, 1_202, 1_203, 1_204, 1_227,
        1_228, 1_229, 1_232, 1_280,
    ];
    let mut tally = Tally::default();
    let mut previous: Vec<Vec<u8>> = Vec::new();
    for round in 0..ROUNDS {
        let len = if rng.below(3) == 0 {
            rng.below(1_300) as usize
        } else {
            lengths[rng.below(lengths.len() as u64) as usize]
        };
        let mut bytes = rng.bytes(len);
        if len > 88 && rng.below(4) != 0 {
            // Plausible headers: a known variant and small numbers.
            bytes[64] = variants[rng.below(variants.len() as u64) as usize];
            let fec_set_index = (rng.below(1_100) as u32) * 32;
            let index = fec_set_index + rng.below(70) as u32;
            bytes[73..77].copy_from_slice(&index.to_le_bytes());
            bytes[79..83].copy_from_slice(&fec_set_index.to_le_bytes());
            bytes[83..85].copy_from_slice(&(rng.below(40) as u16).to_le_bytes());
            bytes[85] = rng.next() as u8;
            if bytes[64] & 0xF0 >= 0x90 {
                bytes[86..88].copy_from_slice(&(88 + rng.below(1_000) as u16).to_le_bytes());
            } else {
                bytes[85..87].copy_from_slice(&(rng.below(40) as u16).to_le_bytes());
                bytes[87..89].copy_from_slice(&(rng.below(40) as u16).to_le_bytes());
            }
            if rng.below(2) == 0 {
                // Sign whatever root there is, so verification passes now and then.
                if let Some(root) = wire::get_merkle_root(&bytes) {
                    let signature = leader.sign_message(root.as_ref());
                    bytes[..64].copy_from_slice(signature.as_ref());
                }
            }
        }
        tally.add(compare(&bytes, &leader.pubkey(), &other, &|| {
            format!("round {round}: {len} bytes {:02x?}", &bytes[..len.min(96)])
        }));
        // Deshred over the last few inputs.
        previous.push(bytes);
        if previous.len() > 3 {
            previous.remove(0);
        }
        let agave = Shredder::deshred(previous.iter()).map_err(|e| e.to_string());
        let ours = sdk::deshred(previous.iter()).map_err(|e| e.to_string());
        assert_eq!(agave, ours, "round {round}: deshred");
    }
    println!(
        "random bytes: {} inputs ({} accepted, {} rejected, {} verify), no panic",
        tally.inputs, tally.accepted, tally.rejected, tally.verified
    );
    assert!(tally.accepted > 100 && tally.verified > 10);
}
