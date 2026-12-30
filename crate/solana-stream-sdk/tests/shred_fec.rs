#![cfg(feature = "udp")]

use std::time::Instant;

use solana_entry::{block_component::BlockComponent, entry::Entry};
use solana_hash::Hash;
use solana_keypair::Keypair;
use solana_ledger::shred::{ProcessShredsStats, Shredder};
use solana_signer::Signer;
use solana_stream_sdk::{
    shred::{recover_fec_set, Shred},
    shreds_udp::{
        decode_udp_datagram, deshred_shreds_to_component, insert_shred, DeshredPolicy,
        ShredInsertOutcome, ShredValidation, ShredsUdpConfig, ShredsUdpState, UdpDatagram,
    },
    BlockComponentPayload,
};

fn fixtures(slot: u64, last_in_slot: bool, marker: bool) -> (Keypair, Vec<Shred>) {
    let signer = Keypair::new_from_array([7; 32]);
    let shredder = Shredder::new(slot, slot - 1, 0, 42).unwrap();
    let component = if marker {
        BlockComponent::new_block_header(slot - 1, Hash::new_from_array([1; 32]).into())
    } else {
        BlockComponent::EntryBatch(vec![Entry::new(&Hash::default(), 1, vec![])])
    };
    let mut shreds: Vec<_> = shredder
        .make_merkle_shreds_from_component(
            &signer,
            &component,
            last_in_slot,
            Hash::default(),
            0,
            0,
            &mut ProcessShredsStats::default(),
        )
        .into_iter()
        .map(|shred| Shred::new_from_serialized_shred(shred.payload().as_ref()).unwrap())
        .collect();
    shreds.sort_by_key(|s| (s.is_code(), s.index()));
    assert_eq!(shreds.len(), 64);
    (signer, shreds)
}

#[test]
fn agave_rc1_local_validator_block_header_survives_loss() {
    use solana_pubkey::Pubkey;
    use solana_stream_sdk::{
        shred::{CODE_SHRED_PAYLOAD_SIZE, DATA_SHRED_PAYLOAD_SIZE},
        BlockMarkerKind,
    };
    use std::{io::Read, str::FromStr};

    // Local Agave v4.5.0-rc.1 (a114a93b) validator blockstore. Concatenated
    // data_shred[slot=1, index=0..32] and code_shred[slot=1, index=0..32],
    // each keyed by big-endian (u64 slot, u64 index). Uncompressed SHA-256:
    // 202c451d6efdb7148273219f725138a1e8c5850d1f4f3f25324b628997bb4a47.
    let bytes = include_bytes!("fixtures/agave-4.5.0-rc.1-slot1-fec0.gz");
    let mut wire = Vec::new();
    flate2::read::GzDecoder::new(bytes.as_slice())
        .read_to_end(&mut wire)
        .unwrap();
    let (data, code) = wire.split_at(32 * DATA_SHRED_PAYLOAD_SIZE);
    assert_eq!(code.len(), 32 * CODE_SHRED_PAYLOAD_SIZE);
    let shreds: Vec<_> = data
        .as_chunks::<DATA_SHRED_PAYLOAD_SIZE>()
        .0
        .iter()
        .map(|s| s.as_slice())
        .chain(
            code.as_chunks::<CODE_SHRED_PAYLOAD_SIZE>()
                .0
                .iter()
                .map(|s| s.as_slice()),
        )
        .map(|wire| Shred::new_from_serialized_shred(wire).unwrap())
        .collect();
    let leader = Pubkey::from_str("ASckeqEr8kG56ByiNcNadWbgDmgNMHvM5sdNNXtBoduL").unwrap();
    for missing in 0..=32 {
        let recovered = recover_fec_set(shreds[missing..32 + missing].iter().rev()).unwrap();
        assert_eq!(recovered, shreds[..32]);
        assert!(recovered.iter().all(|s| s.verify(&leader)));
        assert!(matches!(
            deshred_shreds_to_component(&recovered).unwrap(),
            BlockComponentPayload::BlockMarker {
                kind: BlockMarkerKind::BlockHeader,
                ..
            }
        ));
    }
}

#[test]
fn agave_fec_recovery_reproduces_data_and_leader_proofs() {
    for last_in_slot in [false, true] {
        let (signer, shreds) = fixtures(9, last_in_slot, false);
        assert!(shreds.iter().all(|s| s.check_simd0504().is_ok()));
        for missing in 0..=32 {
            let surviving = shreds[missing..32 + missing].iter().rev();
            let recovered = recover_fec_set(surviving).unwrap();
            assert_eq!(recovered, shreds[..32]);
            assert!(recovered.iter().all(|s| s.verify(&signer.pubkey())));
        }

        // Overspecified, reordered input includes an extra independent parity check.
        assert_eq!(recover_fec_set(shreds.iter().rev()).unwrap(), shreds[..32]);
        assert_eq!(recover_fec_set(&shreds[4..37]).unwrap(), shreds[..32]);
        assert!(recover_fec_set(&shreds[..31]).is_err());
        assert!(recover_fec_set(shreds[..32].iter().chain([&shreds[0]])).is_err());
        let (_, other) = fixtures(10, last_in_slot, false);
        assert!(recover_fec_set(shreds[..31].iter().chain([&other[32]])).is_err());
    }
}

fn datagram(shred: &Shred) -> UdpDatagram {
    UdpDatagram {
        payload: shred.payload().to_vec(),
        received_at: Instant::now(),
        from: "127.0.0.1:8001".parse().unwrap(),
    }
}

#[tokio::test]
async fn late_boundary_unlocks_two_components_without_another_packet() {
    let signer = Keypair::new_from_array([8; 32]);
    let shredder = Shredder::new(8, 7, 0, 42).unwrap();
    let mut stats = ProcessShredsStats::default();
    let mut make = |start, last| {
        let mut batch = shredder.make_merkle_shreds_from_entries(
            &signer,
            &[Entry::new(&Hash::default(), 1, vec![])],
            last,
            Hash::default(),
            start,
            start,
            &mut stats,
        );
        batch.sort_by_key(|s| (s.is_code(), s.index()));
        batch
            .into_iter()
            .map(|s| Shred::new_from_serialized_shred(s.payload().as_ref()).unwrap())
            .collect::<Vec<_>>()
    };
    let a = make(0, false);
    let b = make(32, true);
    let cfg = ShredsUdpConfig::default();
    let state = ShredsUdpState::new_with_validation(&cfg, ShredValidation::default());
    let policy = DeshredPolicy {
        require_code_match: false,
    };
    for shred in b[..32].iter().chain(&a[..31]) {
        let raw = datagram(shred);
        let decoded = decode_udp_datagram(&raw, &state, &cfg).await.unwrap();
        assert!(!matches!(
            insert_shred(decoded, &raw, &state, &cfg, &policy).await,
            ShredInsertOutcome::Ready(_)
        ));
    }

    let raw = datagram(&a[32]);
    let decoded = decode_udp_datagram(&raw, &state, &cfg).await.unwrap();
    let ShredInsertOutcome::Ready(first) = insert_shred(decoded, &raw, &state, &cfg, &policy).await
    else {
        panic!("recovery should expose first component")
    };
    assert_eq!(first.shreds, a[..32]);
    let second = state.next_ready_segment(8, 42).await.unwrap();
    assert_eq!(second.key.fec_set, 32);
    assert_eq!(second.shreds, b[..32]);
    assert!(state.next_ready_segment(8, 42).await.is_none());
}

#[tokio::test]
async fn effective_slot_enforces_family_one_for_both_shred_types() {
    let cfg = ShredsUdpConfig::default();
    let state = ShredsUdpState::new_with_validation(
        &cfg,
        ShredValidation {
            fixed_fec_from: Some(0),
            proof_size_from: Some(10),
            strict_fec_from: Some(12),
        },
    );
    for slot in [9, 10, 12] {
        let (_, shreds) = fixtures(slot, false, false);
        for pos in [0, 32] {
            let mut raw = datagram(&shreds[pos]);
            assert!(decode_udp_datagram(&raw, &state, &cfg).await.is_some());
            raw.payload[64] -= 1; // Agave's sanitized decoder allows variable proof heights.
            assert_eq!(
                decode_udp_datagram(&raw, &state, &cfg).await.is_some(),
                slot < 10
            );
        }

        let mut early_complete = datagram(&shreds[0]);
        early_complete.payload[85] |= 0x40;
        assert!(decode_udp_datagram(&early_complete, &state, &cfg)
            .await
            .is_none());
    }
}

#[tokio::test]
async fn observation_and_checked_paths_deliver_one_component_on_the_32nd_distinct_packet() {
    for marker in [false, true] {
        let (_, shreds) = fixtures(8, true, marker);
        for require_code_match in [false, true] {
            for missing in [0, 1, 16, 32] {
                let cfg = ShredsUdpConfig::default();
                let state = ShredsUdpState::new_with_validation(
                    &cfg,
                    ShredValidation {
                        fixed_fec_from: Some(0),
                        proof_size_from: Some(0),
                        strict_fec_from: Some(0),
                    },
                );
                let policy = DeshredPolicy { require_code_match };
                let original = &shreds[missing..32 + missing];
                let packets = original.iter().rev().chain(original.iter());
                let mut delivered = 0;
                for (i, shred) in packets.enumerate() {
                    let raw = datagram(shred);
                    let decoded = decode_udp_datagram(&raw, &state, &cfg).await.unwrap();
                    if let ShredInsertOutcome::Ready(batch) =
                        insert_shred(decoded, &raw, &state, &cfg, &policy).await
                    {
                        assert_eq!(i, 31);
                        let payload = deshred_shreds_to_component(&batch.shreds).unwrap();
                        assert!(
                            matches!(payload, BlockComponentPayload::BlockMarker { .. }) == marker
                        );
                        assert_eq!(batch.shreds, shreds[..32]);
                        delivered += 1;
                    }
                }

                assert_eq!(delivered, 1);
            }
        }
    }
}
