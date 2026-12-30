//! Boundary header fields and random fuzz differential checks.

use super::{
    inputs::{batches, Rng},
    packet::{compare, Tally},
};
use solana_ledger::shred::Shredder;
use solana_signer::Signer;
use solana_stream_sdk::shred::{self as sdk, wire};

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
