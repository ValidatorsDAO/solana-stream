//! Shreds as they were made.

use super::{
    inputs::{batches, Rng},
    packet::{compare, Tally},
};
use solana_ledger::shred::{layout as agave_layout, Shredder};
use solana_signer::Signer;
use solana_stream_sdk::shred::{self as sdk, Shred};

#[test]
fn shredder_output_decodes_identically() {
    let batches = batches();
    let other = Rng(0x5eed_0101).keypair().pubkey();
    let mut tally = Tally::default();
    let (mut data, mut code, mut resigned, mut last) = (0, 0, 0, 0);
    for batch in batches {
        let leader = batch.leader.pubkey();
        for (i, shred) in batch.shreds.iter().enumerate() {
            let payload = shred.payload().to_vec();
            let t = compare(&payload, &leader, &other, &|| {
                format!("{} shred {i}", batch.label)
            });
            assert_eq!(
                t.accepted, 1,
                "{} shred {i}: Agave's own shred",
                batch.label
            );
            assert_eq!(
                t.verified, 1,
                "{} shred {i}: the leader's signature",
                batch.label
            );
            tally.add(t);
            // With a repair nonce or padding after the shred, as received.
            let mut padded = payload.clone();
            padded.extend_from_slice(&(i as u32).to_le_bytes());
            tally.add(compare(&padded, &leader, &other, &|| {
                format!("{} shred {i} with nonce", batch.label)
            }));
            data += usize::from(shred.is_data());
            code += usize::from(shred.is_code());
            resigned += usize::from(
                agave_layout::is_retransmitter_signed_variant(shred.payload()).unwrap(),
            );
            last += usize::from(shred.last_in_slot());
        }
    }
    println!(
        "shredder output: {} batches, {} shreds \
         ({data} data, {code} code, {resigned} resigned, {last} last-in-slot), \
         {} inputs compared",
        batches.len(),
        data + code,
        tally.inputs
    );
    assert!(data > 1_000 && code > 1_000 && resigned > 300 && last > 10);
}

#[test]
fn deshred_matches_shredder_deshred() {
    let batches = batches();
    let mut cases = 0usize;
    let mut ok = 0usize;
    let mut check = |payloads: &[Vec<u8>], what: &dyn Fn() -> String| {
        let agave = Shredder::deshred(payloads.iter()).map_err(|e| e.to_string());
        let ours = sdk::deshred(payloads.iter()).map_err(|e| e.to_string());
        assert_eq!(agave, ours, "{}", what());
        cases += 1;
        ok += usize::from(agave.is_ok());
    };
    let mut rng = Rng(0x5eed_0002);
    for batch in batches {
        let data = batch.data_payloads();
        let label = &batch.label;
        check(&data, &|| format!("{label}: all data shreds"));
        check(&batch.payloads(), &|| {
            format!("{label}: data and code shreds")
        });
        check(&[], &|| "no shreds".to_string());
        for k in 0..=data.len().min(40) {
            check(&data[..k], &|| format!("{label}: first {k}"));
            check(&data[data.len() - k..], &|| format!("{label}: last {k}"));
        }

        if data.len() > 1 {
            for gap in [0, 1, data.len() / 2, data.len() - 1] {
                let mut with_gap = data.clone();
                with_gap.remove(gap);
                check(&with_gap, &|| format!("{label}: without {gap}"));
                let mut duplicated = data.clone();
                duplicated.insert(gap, data[gap].clone());
                check(&duplicated, &|| format!("{label}: {gap} twice"));
            }

            let mut swapped = data.clone();
            swapped.swap(0, 1);
            check(&swapped, &|| format!("{label}: first two swapped"));
        }

        // Truncated and resized payloads, and corrupted size, flags and index fields.
        let last = data.len() - 1;
        for len in [
            0, 64, 65, 76, 77, 85, 86, 87, 88, 89, 100, 600, 1_051, 1_202,
        ] {
            let mut cut = data.clone();
            cut[last].truncate(len);
            check(&cut, &|| format!("{label}: last cut to {len}"));
        }

        for _ in 0..12 {
            let mut corrupted = data.clone();
            let i = rng.below(data.len() as u64) as usize;
            let (offset, value) = match rng.below(5) {
                0 => (86, rng.next() as u8),   // size, low byte
                1 => (87, rng.below(6) as u8), // size, high byte
                2 => (85, rng.next() as u8),   // flags
                3 => (73, rng.next() as u8),   // index
                _ => (
                    64,
                    [0x5a, 0xa5, 0x66, 0x76, 0x96, 0xb6, 0x86][rng.below(7) as usize],
                ), // variant
            };
            corrupted[i][offset] = value;
            check(&corrupted, &|| {
                format!("{label}: shred {i} byte {offset} = {value}")
            });
        }

        // Indices u32::MAX then 0 are not consecutive (Agave's checked_add); 5 then 6, with
        // the same bytes otherwise, are.
        if data.len() > 1 {
            for (first, second) in [(u32::MAX, 0u32), (5, 6)] {
                let mut pair = vec![data[0].clone(), data[1].clone()];
                pair[0][73..77].copy_from_slice(&first.to_le_bytes());
                pair[1][73..77].copy_from_slice(&second.to_le_bytes());
                pair[0][85] &= !0b1100_0000;
                pair[1][85] |= 0b0100_0000;
                check(&pair, &|| format!("{label}: indices {first} then {second}"));
            }
        }

        // The deshredded bytes decode to the entries that were shredded.
        if let Some(entries) = &batch.entries {
            let shreds: Vec<Shred> = data
                .iter()
                .map(|p| Shred::new_from_serialized_shred(p.as_slice()).unwrap())
                .collect();
            let ours = sdk::deshred(shreds.iter().map(Shred::payload)).unwrap();
            assert_eq!(
                solana_stream_sdk::decode_entries(&ours).unwrap(),
                *entries,
                "{label}"
            );
            // And the UDP receiver's own entry points, which take the SDK's shreds.
            assert_eq!(
                solana_stream_sdk::deshred_shreds_to_entries(&shreds).unwrap(),
                *entries,
                "{label}"
            );
            assert!(
                matches!(
                    solana_stream_sdk::deshred_shreds_to_component(&shreds),
                    Ok(solana_stream_sdk::BlockComponentPayload::Entries(decoded)) if decoded == *entries
                ),
                "{label}"
            );
        }
    }
    println!("deshred: {cases} shred lists compared, {ok} accepted by both");
    assert!(ok > 100 && cases - ok > 1_000);
}
