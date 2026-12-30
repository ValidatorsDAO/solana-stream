use super::{RefusedPosition, ResumePoint};
use solana_stream_sdk::yellowstone_grpc_proto::geyser::SubscribeUpdateAccount;
use solana_stream_sdk::{GeyserSubscribeUpdate, GeyserUpdateOneof};
use std::time::Duration;
use tokio::time::Instant;
use tonic::Status;

#[test]
fn the_words_of_each_server_for_a_slot_it_cannot_replay_from() {
    let text = "broadcast from 100 is not available, last available: 250";
    for (status, oldest_slot) in [
        (Status::out_of_range(text), Some(250)),
        (Status::internal("from_slot is not supported"), None),
        (
            Status::invalid_argument("first available slot: 250"),
            Some(250),
        ),
        (
            Status::invalid_argument("failed to get replay position for slot 100"),
            None,
        ),
        (
            Status::invalid_argument(
                "replay `from_slot` available only for `processed` commitment",
            ),
            None,
        ),
        (
            Status::invalid_argument("blocks are not possible to replay"),
            None,
        ),
        (Status::data_loss(""), None),
    ] {
        let refused = RefusedPosition::from_status(&status);
        assert_eq!(refused, Some(RefusedPosition { oldest_slot }), "{status}");
    }
    // Richat, to a client that reads too slowly: "lagged".
    for status in [
        Status::internal("other"),
        Status::out_of_range("lagged"),
        Status::data_loss("lagged"),
    ] {
        assert_eq!(RefusedPosition::from_status(&status), None, "{status}");
    }
}

fn account(slot: u64) -> GeyserSubscribeUpdate {
    GeyserSubscribeUpdate {
        update_oneof: Some(GeyserUpdateOneof::Account(SubscribeUpdateAccount {
            slot,
            bank_id: Some(7),
            ..Default::default()
        })),
        ..Default::default()
    }
}

#[test]
fn a_position_lost_once_moves_to_the_oldest_slot_and_lost_again_at_once_to_the_tip() {
    let start = Instant::now();
    let at = |secs| start + Duration::from_secs(secs);
    let mut point = ResumePoint::default();
    assert_eq!(point.from_slot(), None);
    point.on_update(&account(500), start);
    assert_eq!(point.from_slot(), Some(499));

    point.on_lost(Some(700), at(60));
    assert_eq!(point.from_slot(), Some(710));
    point.on_lost(Some(720), at(62));
    assert_eq!(point.from_slot(), None);

    // The next cut, with no update in between: the server's oldest slot counts again.
    point.on_lost(Some(1000), at(120));
    assert_eq!(point.from_slot(), Some(1010));
    point.on_lost(None, at(180));
    assert_eq!(point.from_slot(), None);
}

#[test]
fn every_kind_of_update_moves_the_position() {
    use solana_stream_sdk::yellowstone_grpc_proto::geyser::*;
    macro_rules! update {
        ($kind:ident, $message:ident) => {
            GeyserUpdateOneof::$kind($message {
                slot: 500,
                ..Default::default()
            })
        };
    }
    for update in [
        update!(Account, SubscribeUpdateAccount),
        update!(Slot, SubscribeUpdateSlot),
        update!(Transaction, SubscribeUpdateTransaction),
        update!(TransactionStatus, SubscribeUpdateTransactionStatus),
        update!(Block, SubscribeUpdateBlock),
        update!(BlockMeta, SubscribeUpdateBlockMeta),
        update!(Entry, SubscribeUpdateEntry),
        update!(BlockFooter, SubscribeUpdateBlockFooter),
        update!(EntryUpdateParent, SubscribeUpdateEntryUpdateParent),
    ] {
        let update = GeyserSubscribeUpdate {
            update_oneof: Some(update),
            ..Default::default()
        };
        let mut point = ResumePoint::default();
        point.on_update(&update, Instant::now());
        assert_eq!(point.from_slot(), Some(499), "{update:?}");
    }
}

#[test]
fn a_slot_status_ahead_of_the_commitment_does_not_move_the_position() {
    use solana_stream_sdk::yellowstone_grpc_proto::geyser::SubscribeUpdateSlot;
    let mut point = ResumePoint::new(Some(1));
    for (slot, status) in [(500, 1), (510, 0)] {
        let update = GeyserSubscribeUpdate {
            update_oneof: Some(GeyserUpdateOneof::Slot(SubscribeUpdateSlot {
                slot,
                status,
                ..Default::default()
            })),
            ..Default::default()
        };
        point.on_update(&update, Instant::now());
    }
    assert_eq!(point.from_slot(), Some(499));
}

#[test]
fn only_banks_that_were_still_arriving_are_partial() {
    let start = Instant::now();
    let at = |secs| start + Duration::from_secs(secs);
    let mut point = ResumePoint::default();
    let receive = |point: &mut ResumePoint, slot, now| {
        point.on_message(now);
        point.on_update(&account(slot), now);
    };
    let slots = |point: &mut ResumePoint| -> Vec<u64> {
        let banks = point.take_partial_banks();
        banks.iter().map(|bank| bank.slot).collect()
    };
    receive(&mut point, 500, at(0));
    receive(&mut point, 501, at(1));
    assert_eq!(slots(&mut point), [500, 501]);
    assert!(slots(&mut point).is_empty(), "reported twice");

    receive(&mut point, 510, at(10));
    point.on_message(at(20)); // a ping: the bank was complete long before
    assert!(slots(&mut point).is_empty());

    receive(&mut point, 520, at(30));
    point.on_disconnected(Some(515)); // the stream lists them itself
    assert!(slots(&mut point).is_empty());
    assert_eq!(point.from_slot(), Some(515));
}
