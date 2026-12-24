//! Where a new subscription continues, and what the old one left in part.
use solana_stream_sdk::{GeyserBankRef, GeyserSubscribeUpdate, GeyserUpdateOneof};
use std::time::Duration;
use tokio::time::Instant;
use tonic::{Code, Status};

/// The oldest slots a server has are about to go: ask for the ones this far above them.
const OLDEST_SLOT_MARGIN: u64 = 10;

/// A position lost again within this time was outrun by the server's window.
const CHASE: Duration = Duration::from_secs(30);

/// The content of a bank arrives within a slot or two; what is older than this is whole.
const BANK_COMPLETE: Duration = Duration::from_secs(5);

/// Follows a stream, to know where a new one continues and what the old one left in part.
#[derive(Default)]
pub struct ResumePoint {
    /// The one of the request: 0 processed, 1 confirmed, 2 finalized.
    commitment: i32,
    slot: Option<u64>,
    banks: Vec<GeyserBankRef>,
    content_at: Option<Instant>,
    message_at: Option<Instant>,
    lost_at: Option<Instant>,
    lost: Option<LostUpdates>,
}

/// Updates may be missing.
pub struct LostUpdates {
    /// The stream continues from this slot, or at the live tip.
    pub replay_from_slot: Option<u64>,
}

/// The server cannot replay from the slot it was asked for. It gives the same answer from then
/// on.
#[derive(Debug, PartialEq)]
pub struct RefusedPosition {
    /// The oldest slot it has, when it names one.
    pub oldest_slot: Option<u64>,
}

impl RefusedPosition {
    /// The status code differs between servers and between their versions, so the words decide.
    pub fn from_status(status: &Status) -> Option<Self> {
        let message = status.message();
        let slot_after = |words: &str| {
            let (_, rest) = message.split_once(words)?;
            let end = rest.find(|c: char| !c.is_ascii_digit());
            rest[..end.unwrap_or(rest.len())].parse().ok()
        };
        // Yellowstone gRPC, then Richat.
        let oldest_slot = slot_after("is not available, last available: ")
            .or_else(|| slot_after("first available slot: "));
        let refused = oldest_slot.is_some()
            // Yellowstone gRPC without a replay window.
            || message.contains("from_slot is not supported")
            // Richat.
            || message.contains("failed to get replay position for slot")
            || message.contains("replay `from_slot` available only for")
            || message.contains("blocks are not possible to replay")
            // LaserStream. Richat uses this code for a client that reads too slowly, too.
            || (status.code() == Code::DataLoss && !["lagged", "closed"].contains(&message));
        refused.then_some(Self { oldest_slot })
    }
}

impl ResumePoint {
    pub fn new(commitment: Option<i32>) -> Self {
        Self {
            commitment: commitment.unwrap_or_default(),
            ..Self::default()
        }
    }

    /// The slot a new subscription replays from, or [`None`] for the live tip.
    pub fn from_slot(&self) -> Option<u64> {
        self.slot
    }

    /// The slot the chain was at when a stream without a position was opened.
    pub fn on_start(&mut self, slot: u64) {
        self.slot.get_or_insert(slot);
    }

    /// Call for every message, pings included.
    pub fn on_message(&mut self, now: Instant) {
        self.message_at = Some(now);
    }

    pub fn on_update(&mut self, update: &GeyserSubscribeUpdate, now: Instant) {
        let (slot, bank_id) = match &update.update_oneof {
            Some(GeyserUpdateOneof::Transaction(tx)) => (tx.slot, Some(tx.bank_id)),
            Some(GeyserUpdateOneof::Account(account)) => (account.slot, account.bank_id),
            Some(GeyserUpdateOneof::TransactionStatus(tx)) => (tx.slot, Some(tx.bank_id)),
            Some(GeyserUpdateOneof::Entry(entry)) => (entry.slot, Some(entry.bank_id)),
            // A slot filter can report every status. One ahead of the commitment says nothing
            // about the content, which is still to come. (The two enums share their first
            // three values.)
            Some(GeyserUpdateOneof::Slot(slot)) if slot.status != self.commitment => return,
            Some(GeyserUpdateOneof::Slot(slot)) => (slot.slot, None),
            Some(GeyserUpdateOneof::Block(block)) => (block.slot, None),
            Some(GeyserUpdateOneof::BlockMeta(block_meta)) => (block_meta.slot, None),
            Some(GeyserUpdateOneof::BlockFooter(footer)) => (footer.slot, None),
            Some(GeyserUpdateOneof::EntryUpdateParent(parent)) => (parent.slot, None),
            _ => return,
        };
        let resume = self.slot.unwrap_or(0).max(slot.saturating_sub(1));
        self.slot = Some(resume);
        let Some(bank_id) = bank_id else { return };
        self.content_at = Some(now);
        let bank = GeyserBankRef { slot, bank_id };
        if !self.banks.contains(&bank) {
            self.banks.retain(|bank| bank.slot >= resume);
            self.banks.push(bank);
        }
    }

    /// The stream named the slot it replays from, and the banks it delivered in part.
    pub fn on_disconnected(&mut self, replay_from_slot: Option<u64>) {
        // The stream follows the confirmed slot even while the filters match nothing, and
        // every bank it lists as partial is at or above it.
        if replay_from_slot.is_some() {
            self.slot = replay_from_slot;
        }
        self.banks.clear();
    }

    /// The server no longer has the position. Moves to the oldest slot it has, or to the tip.
    pub fn on_lost(&mut self, oldest_slot: Option<u64>, now: Instant) {
        let chasing = self.lost_at.is_some_and(|at| now - at < CHASE);
        self.slot = oldest_slot
            .filter(|_| !chasing)
            .map(|slot| slot + OLDEST_SLOT_MARGIN);
        self.lost_at = Some(now);
        self.lost = Some(LostUpdates {
            replay_from_slot: self.slot,
        });
    }

    /// The stream continues at the live tip, and nobody knows what came in between.
    pub fn on_skipped(&mut self) {
        self.lost = Some(LostUpdates {
            replay_from_slot: None,
        });
    }

    /// What to tell the receiver once the stream continues. Once.
    pub fn take_lost_updates(&mut self) -> Option<LostUpdates> {
        self.lost.take()
    }

    /// The banks that a drop left in part, unless `on_disconnected` reported them. Once.
    pub fn take_partial_banks(&mut self) -> Vec<GeyserBankRef> {
        let banks = std::mem::take(&mut self.banks);
        match (self.content_at, self.message_at) {
            (Some(content), Some(message)) if message - content < BANK_COMPLETE => banks,
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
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
}
