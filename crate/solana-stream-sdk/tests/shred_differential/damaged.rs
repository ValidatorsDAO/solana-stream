//! Shreds that were changed, and bytes that never were a shred.

use super::{
    inputs::{batches, sample, Rng},
    packet::{agave_verify_packet, compare, Tally},
};
use solana_ledger::shred::layout as agave_layout;
use solana_signer::Signer;
use solana_stream_sdk::shred::{wire, Shred};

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
