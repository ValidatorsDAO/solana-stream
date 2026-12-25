//! From datagrams to entries.

use super::from_ledger;
use crate::{
    block_marker::BlockMarkerKind,
    shred::{self, Shred},
    shreds_udp::{
        config::ShredsUdpConfig,
        deshred::deshred_shreds_to_entries,
        fec_batch::{FecKey, Recovery},
        insert::{insert_shred, DeshredPolicy, ShredInsertOutcome},
        prefilter::{decode_shred, decode_udp_datagram},
        receiver::UdpDatagram,
        run::{process_ready_batch, ReadyBatchOutcome},
        state::{RecoveryMode, ShredValidation, ShredsUdpState, DATA_ONLY_CODE_MATCH_ERROR},
    },
};
use solana_entry::block_component::VersionedBlockMarker;
use solana_entry::entry::Entry;
use solana_hash::Hash;
use solana_keypair::Keypair;
use solana_ledger::shred::{ProcessShredsStats, Shredder};
use std::{
    sync::{atomic::Ordering, Arc},
    time::{Duration, Instant},
};

#[tokio::test]
async fn data_only_ignores_decoded_coding_and_rejects_checked_policy_before_buffering() {
    let agave = Shredder::new(8, 7, 0, 42).unwrap();
    let shreds = agave.make_merkle_shreds_from_entries(
        &Keypair::new(),
        &[Entry::new(&Hash::default(), 1, vec![])],
        true,
        Hash::default(),
        0,
        0,
        &mut ProcessShredsStats::default(),
    );
    let cfg = ShredsUdpConfig::default();
    let state = ShredsUdpState::new_with_recovery_mode(
        &cfg,
        ShredValidation::default(),
        RecoveryMode::DataOnly,
    )
    .unwrap();
    for shred in shreds {
        let shred = from_ledger(shred);
        let raw = UdpDatagram {
            payload: shred.payload().to_vec(),
            received_at: Instant::now(),
            from: "127.0.0.1:8001".parse().unwrap(),
        };
        // A custom caller can bypass the state's UDP prefilter entirely.
        let decoded = decode_shred(&raw.payload).unwrap();
        let outcome = insert_shred(
            decoded,
            &raw,
            &state,
            &cfg,
            &DeshredPolicy {
                require_code_match: shred.is_data(),
            },
        )
        .await;
        if shred.is_data() {
            assert!(
                matches!(outcome, ShredInsertOutcome::Deferred { reason, .. }
                if reason == DATA_ONLY_CODE_MATCH_ERROR)
            );
        } else {
            assert!(decode_udp_datagram(&raw, &state, &cfg).await.is_none());
            assert!(matches!(outcome, ShredInsertOutcome::Skipped));
        }
    }
    assert!(state.recent.lock().await.require_code_match.is_none());
    assert!(state.shred_buffer.lock().await.entries.is_empty());
    assert!(state.slot_data_buffer.lock().await.entries.is_empty());
}

#[test]
fn deshred_decodes_agave_wincode_entries() {
    let keypair = Keypair::new();
    let entries = vec![Entry::new(&Hash::default(), 1, vec![])];
    let shredder = Shredder::new(2, 1, 0, 42).expect("create shredder");
    let mut stats = ProcessShredsStats::default();
    let shreds: Vec<_> = shredder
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

    let decoded = deshred_shreds_to_entries(&shreds).expect("decode entries");

    assert_eq!(decoded, entries);
}

#[tokio::test]
async fn udp_receiver_reports_markers_by_kind_and_keeps_following_entry_batches() {
    use solana_entry::block_component::{BlockComponent, BlockFooterV1, UpdateParentV1};

    let keypair = Keypair::new();
    let shredder = Shredder::new(2, 1, 0, 42).expect("create shredder");
    let mut stats = ProcessShredsStats::default();
    let entries_a = vec![Entry::new(&Hash::default(), 1, vec![]); 3];
    let entries_b = vec![Entry::new(&Hash::default(), 2, vec![]); 5];
    let header = BlockComponent::new_block_header(1, Hash::new_from_array([0x11; 32]).into());
    let update_parent =
        BlockComponent::BlockMarker(VersionedBlockMarker::from_update_parent(UpdateParentV1 {
            new_parent_slot: 0,
            new_parent_block_id: Hash::new_from_array([0x22; 32]).into(),
        }));
    let footer =
        BlockComponent::BlockMarker(VersionedBlockMarker::from_block_footer(BlockFooterV1 {
            bank_hash: Hash::new_from_array([0x33; 32]),
            block_producer_time_nanos: 1_700_000_000_000_000_000,
            block_user_agent: b"agave".to_vec(),
            block_final_cert: None,
            skip_reward_cert: None,
            notar_reward_cert: None,
        }));

    #[derive(Default)]
    struct SlotShreds {
        data: Vec<Shred>,
        next_data_index: u32,
        next_code_index: u32,
    }
    impl SlotShreds {
        fn push(&mut self, shreds: impl IntoIterator<Item = solana_ledger::shred::Shred>) {
            for shred in shreds.into_iter().map(from_ledger) {
                if shred.is_data() {
                    self.next_data_index = self.next_data_index.max(shred.index() + 1);
                    self.data.push(shred);
                } else {
                    self.next_code_index = self.next_code_index.max(shred.index() + 1);
                }
            }
        }
    }

    let mut slot = SlotShreds::default();
    slot.push(shredder.make_merkle_shreds_from_component(
        &keypair,
        &header,
        false,
        Hash::default(),
        slot.next_data_index,
        slot.next_code_index,
        &mut stats,
    ));
    slot.push(
        shredder
            .make_shreds_from_data_slice(
                &keypair,
                &[0u8; 8],
                false,
                Hash::default(),
                slot.next_data_index,
                slot.next_code_index,
                &mut stats,
            )
            .expect("shred the empty entry batch"),
    );
    slot.push(shredder.make_merkle_shreds_from_entries(
        &keypair,
        &entries_a,
        false,
        Hash::default(),
        slot.next_data_index,
        slot.next_code_index,
        &mut stats,
    ));
    slot.push(shredder.make_merkle_shreds_from_component(
        &keypair,
        &update_parent,
        false,
        Hash::default(),
        slot.next_data_index,
        slot.next_code_index,
        &mut stats,
    ));
    slot.push(shredder.make_merkle_shreds_from_entries(
        &keypair,
        &entries_b,
        false,
        Hash::default(),
        slot.next_data_index,
        slot.next_code_index,
        &mut stats,
    ));
    slot.push(shredder.make_merkle_shreds_from_component(
        &keypair,
        &footer,
        true,
        Hash::default(),
        slot.next_data_index,
        slot.next_code_index,
        &mut stats,
    ));

    let cfg = ShredsUdpConfig::default();
    let state = ShredsUdpState::new(&cfg);
    let policy = DeshredPolicy {
        require_code_match: false,
    };
    let watch_cfg = Arc::new(cfg.watch_config());
    let from: std::net::SocketAddr = "127.0.0.1:8001".parse().unwrap();

    let mut outcomes = Vec::new();
    for shred in slot.data {
        let datagram = UdpDatagram {
            payload: shred.payload().as_ref().to_vec(),
            received_at: Instant::now(),
            from,
        };
        let decoded = decode_udp_datagram(&datagram, &state, &cfg)
            .await
            .expect("prefilter accepts the data shred");
        if let ShredInsertOutcome::Ready(ready) =
            insert_shred(decoded, &datagram, &state, &cfg, &policy).await
        {
            outcomes.push(process_ready_batch(ready, &state, &cfg, watch_cfg.clone()).await);
        }
    }

    assert_eq!(
        outcomes,
        vec![
            ReadyBatchOutcome::Marker(BlockMarkerKind::BlockHeader),
            ReadyBatchOutcome::Entries(0),
            ReadyBatchOutcome::Entries(entries_a.len()),
            ReadyBatchOutcome::Marker(BlockMarkerKind::UpdateParent),
            ReadyBatchOutcome::Entries(entries_b.len()),
            ReadyBatchOutcome::Marker(BlockMarkerKind::BlockFooter),
        ]
    );
    let metrics = state.metrics();
    for (kind, expected) in [
        (BlockMarkerKind::BlockHeader, 1),
        (BlockMarkerKind::UpdateParent, 1),
        (BlockMarkerKind::BlockFooter, 1),
        (BlockMarkerKind::GenesisCertificate, 0),
        (BlockMarkerKind::Unknown, 0),
    ] {
        assert_eq!(metrics.block_marker_count(kind), expected, "{kind:?}");
    }
    assert_eq!(metrics.entry_decode_failed.load(Ordering::Relaxed), 0);
    assert!(state.recent.lock().await.suppressed.entries.is_empty());
}

#[tokio::test]
async fn completed_fec_sets_are_skipped_for_exactly_their_ttl() {
    let keypair = Keypair::new_from_array([9; 32]);
    let shredder = Shredder::new(10, 9, 0, 42).expect("shredder");
    let shred = shredder
        .make_merkle_shreds_from_entries(
            &keypair,
            &[Entry::new(&Hash::default(), 1, vec![])],
            true,
            Hash::default(),
            0,
            0,
            &mut ProcessShredsStats::default(),
        )
        .into_iter()
        .map(from_ledger)
        .find(Shred::is_data)
        .expect("a data shred");
    let cfg = ShredsUdpConfig {
        completed_ttl: Duration::from_millis(50),
        ..ShredsUdpConfig::default()
    };
    let state = ShredsUdpState::new(&cfg);
    let policy = DeshredPolicy {
        require_code_match: false,
    };
    let datagram = UdpDatagram {
        payload: shred.payload().as_ref().to_vec(),
        received_at: Instant::now(),
        from: "127.0.0.1:8001".parse().unwrap(),
    };
    let key = FecKey {
        slot: shred.slot(),
        version: shred.version(),
        fec_set: shred.fec_set_index(),
    };
    let insert = || async {
        let decoded = decode_udp_datagram(&datagram, &state, &cfg)
            .await
            .expect("prefilter accepts the shred");
        insert_shred(decoded, &datagram, &state, &cfg, &policy).await
    };

    state.mark_completed(key).await;
    assert!(
        matches!(insert().await, ShredInsertOutcome::Skipped),
        "a shred of a completed FEC set within its TTL must be skipped"
    );
    // Past the TTL, before the next prune (every 250 ms): the entry's own age decides.
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert!(
        !matches!(insert().await, ShredInsertOutcome::Skipped),
        "a shred must be accepted once the completed entry is older than its TTL"
    );
}

#[tokio::test]
async fn early_observation_beats_the_recovery_threshold() {
    let cfg = ShredsUdpConfig::default();
    let state = ShredsUdpState::new_with_validation(&cfg, ShredValidation::default());
    let policy = DeshredPolicy {
        require_code_match: false,
    };
    let shreds = Shredder::new(8, 7, 0, 42)
        .unwrap()
        .make_merkle_shreds_from_entries(
            &Keypair::new(),
            &[Entry::new(&Hash::default(), 1, vec![])],
            false,
            Hash::default(),
            0,
            0,
            &mut ProcessShredsStats::default(),
        );
    let data = shreds
        .iter()
        .find(|shred| shred.is_data() && shred.index() == 0)
        .unwrap();
    let mut packets: Vec<_> = shreds
        .iter()
        .filter(|shred| shred.is_code())
        .take(31)
        .map(|shred| shred.payload().to_vec())
        .collect();
    let mut early = data.payload().to_vec();
    // Historical observation mode permits a short batch ending at index 0.
    early[85] |= shred::FLAG_DATA_COMPLETE_SHRED;
    packets.push(early);
    for (i, payload) in packets.into_iter().enumerate() {
        let raw = UdpDatagram {
            payload,
            received_at: Instant::now(),
            from: "127.0.0.1:8001".parse().unwrap(),
        };
        let decoded = decode_udp_datagram(&raw, &state, &cfg).await.unwrap();
        let ready = insert_shred(decoded, &raw, &state, &cfg, &policy).await;
        assert_eq!(matches!(ready, ShredInsertOutcome::Ready(_)), i == 31);
    }
    let batches = state.shred_buffer.lock().await;
    assert!(matches!(
        batches.entries.values().next().unwrap().recovery,
        Recovery::Waiting
    ));
}
