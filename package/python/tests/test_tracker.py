import pytest
from conftest import meta, slot_status, transaction

from solana_stream_sdk import geyser
from solana_stream_sdk._tracker import Tracker


def see(tracker, update, commitment=geyser.PROCESSED):
    return tracker.observe(update.WhichOneof("update_oneof"), update, commitment)


@pytest.mark.parametrize(
    ("commitment", "start"),
    [(geyser.PROCESSED, 131), (geyser.CONFIRMED, 131), (geyser.FINALIZED, 100)],
)
def test_the_position_follows_the_commitment_of_the_request(commitment, start):
    tracker = Tracker(None)
    see(tracker, transaction(100), commitment)
    see(tracker, meta(100), commitment)
    see(tracker, slot_status(100, geyser.SLOT_FINALIZED), commitment)
    # With finalized updates, those of the slots 101 to 131 are still to come.
    see(tracker, slot_status(131, geyser.SLOT_CONFIRMED), commitment)
    see(tracker, slot_status(132, geyser.SLOT_PROCESSED), commitment)
    assert tracker.connect() == start


def test_before_a_slot_is_confirmed_the_stream_goes_on_from_the_first_one():
    tracker = Tracker(None)
    see(tracker, slot_status(103, geyser.SLOT_PROCESSED))
    assert tracker.connect() is None  # A status alone is no position.
    see(tracker, transaction(101))
    see(tracker, transaction(100))
    assert tracker.connect() == 100

    tracker = Tracker(90)
    see(tracker, transaction(100))
    assert tracker.connect() == 90


def test_a_bank_in_part_is_reported_once_and_its_rest_is_left_out():
    tracker = Tracker(None)
    for update in (transaction(100), meta(100), slot_status(100, geyser.SLOT_CONFIRMED)):
        see(tracker, update)
    see(tracker, transaction(102))
    see(tracker, transaction(101))
    assert tracker.disconnect() == ((101, 101), (102, 102))
    assert tracker.connect() == 100  # So 101 and 102 come again.
    assert see(tracker, transaction(100))
    assert see(tracker, transaction(101))
    see(tracker, meta(101))
    # 100 was whole before, 101 is now, and 102 has not begun.
    assert tracker.disconnect() == ()

    see(tracker, transaction(103))
    tracker.disconnect()
    tracker.lose(None, 0)  # At the live slot: 103 does not come again.
    assert tracker.connect() is None
    assert not see(tracker, transaction(103))
    assert not see(tracker, meta(103, "mine"))
    assert see(tracker, transaction(104))


def test_a_refused_position_moves_to_the_oldest_slot_and_then_to_the_live_one():
    tracker = Tracker(500)
    tracker.lose(700, 0)
    assert tracker.connect() == 710
    tracker.lose(720, 2)
    assert tracker.connect() is None  # The server is faster than the stream.
    tracker.lose(1000, 60)
    assert tracker.connect() == 1010


def test_banks_up_to_a_finalized_slot_are_forgotten():
    tracker = Tracker(None)
    for slot in range(100, 110):
        see(tracker, transaction(slot))
        if slot % 2 == 0:
            see(tracker, meta(slot))
    see(tracker, slot_status(109, geyser.SLOT_FINALIZED))
    assert not tracker._open and not tracker._complete and not tracker._discarded


def test_filters_of_the_stream_are_hidden():
    tracker = Tracker(None)
    assert not see(tracker, meta(99))
    both = meta(100, "mine")
    assert see(tracker, both)
    assert both.filters == ["mine"]


def test_an_account_from_the_start_of_the_validator_has_no_bank():
    tracker = Tracker(None)
    update = geyser.SubscribeUpdate(filters=["all"])
    update.account.slot = 5
    assert see(tracker, update)
    assert tracker.connect() is None
