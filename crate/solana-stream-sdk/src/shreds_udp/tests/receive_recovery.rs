//! Recovery threshold and completed-FEC TTL tests.

use super::from_ledger;
use crate::{
    shred::{self, Shred},
    shreds_udp::{
        config::ShredsUdpConfig,
        fec_batch::{FecKey, Recovery},
        insert::{insert_shred, DeshredPolicy, ShredInsertOutcome},
        prefilter::decode_udp_datagram,
        receiver::UdpDatagram,
        state::{ShredValidation, ShredsUdpState},
    },
};
use solana_entry::entry::Entry;
use solana_hash::Hash;
use solana_keypair::Keypair;
use solana_ledger::shred::{ProcessShredsStats, Shredder};
use std::time::{Duration, Instant};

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
