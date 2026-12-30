//! What waits for the rest of its erasure batch or slot.

use super::from_ledger;
use crate::{
    shred::{self, Shred},
    shreds_udp::{
        config::ShredsUdpConfig,
        deshred::deshred_shreds_to_entries,
        fec_batch::{FecKey, ShredBatch},
        insert::{insert_shred, DeshredPolicy, ShredInsertOutcome},
        metrics::ShredMetrics,
        prefilter::decode_udp_datagram,
        receiver::UdpDatagram,
        slot_batch::SlotDataBatch,
        state::{RecoveryMode, ShredValidation, ShredsUdpState},
    },
};
use solana_entry::entry::Entry;
use solana_hash::Hash;
use solana_keypair::Keypair;
use solana_ledger::shred::{ProcessShredsStats, Shredder};
use std::{collections::BTreeSet, time::Instant};

#[test]
fn slot_data_batch_decodes_segments_across_fec_sets() {
    let keypair = Keypair::new();
    let entries = vec![Entry::new(&Hash::default(), 1, vec![]); 4096];
    let shredder = Shredder::new(2, 1, 0, 42).expect("create shredder");
    let mut stats = ProcessShredsStats::default();
    let data_shreds: Vec<_> = shredder
        .make_merkle_shreds_from_entries(
            &keypair,
            &entries,
            true,
            Hash::default(),
            0,
            0,
            &mut stats,
        )
        .into_iter()
        .map(from_ledger)
        .filter(Shred::is_data)
        .collect();
    let fec_sets: BTreeSet<_> = data_shreds.iter().map(Shred::fec_set_index).collect();
    assert!(
        fec_sets.len() > 1,
        "test data should span multiple FEC sets"
    );

    let metrics = ShredMetrics::default();
    let mut batch = SlotDataBatch::default();
    let mut ready = None;
    for shred in data_shreds {
        ready = batch.insert_data_shred(shred, &metrics);
        if ready.is_some() {
            break;
        }
    }

    let shreds = ready.expect("complete slot data segment");
    assert_eq!(shreds.first().map(Shred::index), Some(0));
    assert!(shreds.last().is_some_and(Shred::data_complete));

    let decoded = deshred_shreds_to_entries(&shreds).expect("decode entries");
    assert_eq!(decoded, entries);
}

#[test]
fn slot_data_batch_skips_incomplete_leading_segment() {
    let keypair = Keypair::new();
    let first_entries = vec![Entry::new(&Hash::default(), 1, vec![]); 256];
    let second_entries = vec![Entry::new(&Hash::default(), 2, vec![]); 256];
    let shredder = Shredder::new(3, 1, 0, 42).expect("create shredder");
    let mut stats = ProcessShredsStats::default();
    let first_data: Vec<_> = shredder
        .make_merkle_shreds_from_entries(
            &keypair,
            &first_entries,
            false,
            Hash::default(),
            0,
            0,
            &mut stats,
        )
        .into_iter()
        .map(from_ledger)
        .filter(Shred::is_data)
        .collect();
    let next_index = first_data.last().map_or(0, |shred| shred.index() + 1);
    let second_data: Vec<_> = shredder
        .make_merkle_shreds_from_entries(
            &keypair,
            &second_entries,
            true,
            Hash::default(),
            next_index,
            0,
            &mut stats,
        )
        .into_iter()
        .map(from_ledger)
        .filter(Shred::is_data)
        .collect();

    let metrics = ShredMetrics::default();
    let mut batch = SlotDataBatch::default();
    let mut ready = None;
    for shred in first_data.into_iter().skip(1).chain(second_data.clone()) {
        ready = batch.insert_data_shred(shred, &metrics);
        if ready.is_some() {
            break;
        }
    }

    let shreds = ready.expect("second complete segment");
    assert_eq!(shreds.first().map(Shred::index), Some(next_index));
    assert_eq!(
        shreds.last().map(Shred::index),
        second_data.last().map(Shred::index)
    );

    let decoded = deshred_shreds_to_entries(&shreds).expect("decode entries");
    assert_eq!(decoded, second_entries);
}

#[tokio::test]
async fn segment_cleanup_covers_every_fec_in_the_component() {
    let agave = Shredder::new(8, 7, 0, 42).unwrap();
    let data: Vec<_> = agave
        .make_merkle_shreds_from_entries(
            &Keypair::new(),
            &vec![Entry::new(&Hash::default(), 1, vec![]); 2000],
            true,
            Hash::default(),
            0,
            0,
            &mut ProcessShredsStats::default(),
        )
        .into_iter()
        .map(from_ledger)
        .filter(Shred::is_data)
        .collect();
    let fec_count = data.len() / shred::DATA_SHREDS_PER_FEC_BLOCK;
    assert!(fec_count > 1);
    for success in [true, false] {
        let cfg = ShredsUdpConfig::default();
        let state = ShredsUdpState::new_with_validation(&cfg, ShredValidation::default());
        let policy = DeshredPolicy {
            require_code_match: false,
        };
        let mut ready = None;
        for s in &data {
            let raw = UdpDatagram {
                payload: s.payload().to_vec(),
                received_at: Instant::now(),
                from: "127.0.0.1:8001".parse().unwrap(),
            };
            let decoded = decode_udp_datagram(&raw, &state, &cfg).await.unwrap();
            if let ShredInsertOutcome::Ready(segment) =
                insert_shred(decoded, &raw, &state, &cfg, &policy).await
            {
                ready = Some(segment);
            }
        }

        let ready = ready.unwrap();
        if success {
            state.complete_segment(&ready).await;
        } else {
            state.suppress_segment(&ready).await;
        }

        assert_eq!(state.shred_buffer.lock().await.resident, 0);
        let recent = state.recent.lock().await;
        let history = if success {
            &recent.completed
        } else {
            &recent.suppressed
        };
        assert_eq!(history.entries.len(), fec_count);
    }
}

#[test]
fn recovery_runs_only_for_missing_data_or_an_unchecked_full_set() {
    let agave = Shredder::new(8, 7, 0, 42).unwrap();
    let mut shreds: Vec<_> = agave
        .make_merkle_shreds_from_entries(
            &Keypair::new(),
            &vec![Entry::new(&Hash::default(), 1, vec![]); 2000],
            true,
            Hash::default(),
            0,
            0,
            &mut ProcessShredsStats::default(),
        )
        .into_iter()
        .map(from_ledger)
        .filter(|s| s.fec_set_index() == 0)
        .collect();
    shreds.sort_by_key(|s| (s.is_code(), s.index()));
    assert!(!shreds[31].data_complete());
    let metrics = ShredMetrics::default();
    let mut batch = ShredBatch::default();
    for shred in &shreds[..32] {
        batch.insert_data_shred(shred.clone(), &metrics);
    }

    for shred in &shreds[32..] {
        batch.insert_code_shred(shred.clone(), &metrics);
        assert!(!batch.needs_recovery(false), "late parity after all data");
    }

    for success in [true, false] {
        let mut batch = ShredBatch::default();
        for shred in &shreds[..31] {
            batch.insert_data_shred(shred.clone(), &metrics);
        }
        batch.insert_code_shred(shreds[32].clone(), &metrics);
        let (_, ticket) = batch.take_recovery_inputs(true).unwrap();
        ticket.unwrap().set(success).unwrap();
        batch.insert_data_shred(shreds[31].clone(), &metrics);
        let retry = batch.take_recovery_inputs(true);
        assert_eq!(retry.is_some(), !success);
        if let Some((inputs, retry_ticket)) = retry {
            assert_eq!(inputs.len(), 33, "revalidate the received parity");
            assert!(retry_ticket.is_none());
        }

        assert!(batch.take_recovery_inputs(true).is_none());
    }
}

#[tokio::test]
async fn evicting_fec_status_cannot_mix_roots_in_a_retained_slot() {
    let agave = Shredder::new(8, 7, 0, 42).unwrap();
    let make = |hashes| {
        let mut shreds: Vec<_> = agave
            .make_merkle_shreds_from_entries(
                &Keypair::new(),
                &[Entry::new(&Hash::default(), hashes, vec![])],
                true,
                Hash::default(),
                0,
                0,
                &mut ProcessShredsStats::default(),
            )
            .into_iter()
            .map(from_ledger)
            .filter(Shred::is_data)
            .collect();
        shreds.sort_by_key(Shred::index);
        shreds
    };
    let a = make(1);
    let b = make(2);
    let cfg = ShredsUdpConfig::default();
    for mode in [RecoveryMode::DataOnly, RecoveryMode::Recover] {
        let state = ShredsUdpState::new_with_recovery_mode(
            &cfg,
            ShredValidation {
                strict_fec_from: Some(0),
                ..Default::default()
            },
            mode,
        )
        .unwrap();
        let policy = DeshredPolicy {
            require_code_match: false,
        };
        for (i, s) in a[..1].iter().chain(&b[1..]).enumerate() {
            let raw = UdpDatagram {
                payload: s.payload().to_vec(),
                received_at: Instant::now(),
                from: "127.0.0.1:8001".parse().unwrap(),
            };
            if i == 0 {
                let mut wrong_proof_height = raw.clone();
                wrong_proof_height.payload[64] -= 1;
                assert!(decode_udp_datagram(&wrong_proof_height, &state, &cfg)
                    .await
                    .is_none());
            }

            let decoded = decode_udp_datagram(&raw, &state, &cfg).await.unwrap();
            assert!(!matches!(
                insert_shred(decoded, &raw, &state, &cfg, &policy).await,
                ShredInsertOutcome::Ready(_)
            ));
            if i == 0 {
                state
                    .remove_batch(&FecKey {
                        slot: 8,
                        version: 42,
                        fec_set: 0,
                    })
                    .await;
            }
        }

        let slots = state.slot_data_buffer.lock().await;
        assert_eq!(slots.entries.values().next().unwrap().data_shreds.len(), 1);
    }
}
