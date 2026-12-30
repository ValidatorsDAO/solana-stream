//! Proof-size, variant round-trip, and slot-limit differential checks.

use super::{
    inputs::{batches, Rng},
    packet::{compare, Tally},
};
use solana_ledger::shred::{self as agave, layout as agave_layout};
use solana_signer::Signer;
use solana_stream_sdk::shred as sdk;

/// Proof sizes other than the 6 of a 32:32 batch: the variant byte sets where the
/// proof starts, and a leaf index must be below `2^proof_size`. Each case is signed over
/// the root Agave computes, so both sides must accept the signature exactly when the
/// decoders agree there is a root.
#[test]
fn every_proof_size_gives_the_same_root_and_signature_check() {
    let batches = batches();
    let other = Rng(0x5eed_0105).keypair().pubkey();
    let mut tally = Tally::default();
    let mut rng = Rng(0x5eed_0003);

    for batch in batches.iter().step_by(7) {
        let leader = batch.leader.pubkey();

        for shred in batch.shreds.iter().step_by(5) {
            for proof_size in 0..=15u8 {
                let mut bytes = shred.payload().to_vec();
                bytes[64] = (bytes[64] & 0xF0) | proof_size;

                if shred.is_data() {
                    // A size that fits every proof size.
                    let size = 88 + rng.below(400) as u16;
                    bytes[86..88].copy_from_slice(&size.to_le_bytes());
                }

                // Sign the root Agave's decoder computes, if it computes one.
                if let Ok(root) = agave::Shred::new_from_serialized_shred(bytes.clone())
                    .and_then(|s| s.merkle_root())
                {
                    let signature = batch.leader.sign_message(root.as_ref());
                    bytes[..64].copy_from_slice(signature.as_ref());
                }
                tally.add(compare(&bytes, &leader, &other, &|| {
                    format!("{}: proof size {proof_size}", batch.label)
                }));
            }
        }
    }
    println!(
        "proof sizes: {} inputs compared ({} accepted, {} with the leader's signature)",
        tally.inputs, tally.accepted, tally.verified
    );

    assert!(tally.verified > 100);
}

/// Every variant byte: accepted exactly when Agave accepts it, with Agave's shred type,
/// proof size and resigned bit, and `u8::from` gives the byte back.
#[test]
fn variant_byte_round_trips_as_in_agave() {
    let mut accepted = 0;

    for byte in 0..=u8::MAX {
        let mut bytes = vec![0u8; 65];
        bytes[64] = byte;
        let agave = agave_layout::get_shred_type(&bytes).map(|t| {
            (
                u8::from(t),
                byte & 0x0F,
                agave_layout::is_retransmitter_signed_variant(&bytes).unwrap(),
            )
        });
        let ours = sdk::ShredVariant::try_from(byte).map(|variant| {
            assert_eq!(u8::from(variant), byte, "{byte:#04x} round trip");
            (
                sdk::ShredType::from(variant) as u8,
                variant.proof_size(),
                variant.resigned(),
            )
        });

        assert_eq!(agave.ok(), ours.ok(), "variant byte {byte:#04x}");
        accepted += usize::from(agave_layout::get_shred_type(&bytes).is_ok());
    }

    // 0x6?, 0x7?, 0x9? and 0xb?.
    assert_eq!(accepted, 64);
}

/// A coding shred's erasure batch has to end inside the slot: its last data shred
/// (`fec_set_index + num_data_shreds - 1`) and its last coding shred
/// (`index - position + num_coding_shreds - 1`) below 32,768. Each case puts one of them
/// two below to two past the limit with every other field valid, so the limit alone
/// decides, and both sides must flip from accept to reject at the same place.
#[test]
fn erasure_batch_ends_at_the_slot_limit_as_in_agave() {
    let other = Rng(0x5eed_0104).keypair().pubkey();
    let max = sdk::MAX_DATA_SHREDS_PER_SLOT as i64;

    assert_eq!(sdk::MAX_CODE_SHREDS_PER_SLOT as i64, max);
    let mut tally = Tally::default();

    for batch in batches().iter().step_by(4) {
        let leader = batch.leader.pubkey();
        let Some(shred) = batch.shreds.iter().find(|s| s.is_code()) else {
            continue;
        };
        let base = shred.payload().to_vec();

        for count in [2u16, 3, 32, 64, 256] {
            for past in -2i64..=2 {
                // The batch's last data shred at `max - 1 + past`.
                let fec_set_index = (max - i64::from(count) + past) as u32;
                let mut last_data = base.clone();
                last_data[79..83].copy_from_slice(&fec_set_index.to_le_bytes());
                last_data[83..85].copy_from_slice(&count.to_le_bytes());

                // The batch's last coding shred at `max - 1 + past`; position 0, so the
                // shred's own index is the first coding index (below the limit here).
                let index = (max - i64::from(count) + past) as u32;
                let mut last_code = base.clone();
                last_code[73..77].copy_from_slice(&index.to_le_bytes());
                last_code[85..87].copy_from_slice(&count.to_le_bytes());
                last_code[87..89].copy_from_slice(&0u16.to_le_bytes());

                for (bytes, which) in [(last_data, "data"), (last_code, "coding")] {
                    let t = compare(&bytes, &leader, &other, &|| {
                        format!(
                            "{}: last {which} shred {past} past the limit, {count} shreds",
                            batch.label
                        )
                    });

                    assert_eq!(
                        t.accepted == 1,
                        past <= 0,
                        "{}: last {which} shred {past} past the limit",
                        batch.label
                    );
                    tally.add(t);
                }
            }
        }
    }
    println!(
        "slot limit: {} inputs compared ({} accepted, {} rejected)",
        tally.inputs, tally.accepted, tally.rejected
    );

    assert!(tally.accepted > 100 && tally.rejected > 50);
}
