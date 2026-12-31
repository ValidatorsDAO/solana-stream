package solanastream

import (
	"slices"
	"testing"
	"time"

	"github.com/ValidatorsDAO/solana-stream/package/go/geyser"
)

const (
	processed = geyser.CommitmentLevel_PROCESSED
	confirmed = geyser.CommitmentLevel_CONFIRMED
	finalized = geyser.CommitmentLevel_FINALIZED
)

func transaction(slot uint64) *geyser.SubscribeUpdate {
	return &geyser.SubscribeUpdate{Filters: []string{"all"}, UpdateOneof: &geyser.SubscribeUpdate_Transaction{
		Transaction: &geyser.SubscribeUpdateTransaction{Slot: slot, BankId: slot},
	}}
}

// meta is what the filter of the stream itself brings at the end of a bank.
func meta(slot uint64) *geyser.SubscribeUpdate {
	return &geyser.SubscribeUpdate{Filters: []string{reconnectFilter}, UpdateOneof: &geyser.SubscribeUpdate_BlockMeta{
		BlockMeta: &geyser.SubscribeUpdateBlockMeta{Slot: slot, BankId: slot},
	}}
}

func slotStatus(slot uint64, status geyser.SlotStatus) *geyser.SubscribeUpdate {
	return &geyser.SubscribeUpdate{Filters: []string{reconnectFilter}, UpdateOneof: &geyser.SubscribeUpdate_Slot{
		Slot: &geyser.SubscribeUpdateSlot{Slot: slot, BankId: &slot, Status: status},
	}}
}

func TestThePositionFollowsTheCommitmentOfTheRequest(t *testing.T) {
	for _, test := range []struct {
		commitment geyser.CommitmentLevel
		from       uint64
	}{{processed, 131}, {confirmed, 131}, {finalized, 100}} {
		tracker := newTracker(0)
		tracker.observe(transaction(100), test.commitment)
		tracker.observe(meta(100), test.commitment)
		tracker.observe(slotStatus(100, geyser.SlotStatus_SLOT_FINALIZED), test.commitment)
		// With finalized updates, those of the slots 101 to 131 are still to come.
		tracker.observe(slotStatus(131, geyser.SlotStatus_SLOT_CONFIRMED), test.commitment)
		tracker.observe(slotStatus(132, geyser.SlotStatus_SLOT_PROCESSED), test.commitment)
		if from := tracker.connect(); from != test.from {
			t.Errorf("%v goes on from slot %d, not %d", test.commitment, from, test.from)
		}
	}
}

func TestBeforeASlotIsConfirmedTheStreamGoesOnFromTheFirstOne(t *testing.T) {
	tracker := newTracker(0)
	tracker.observe(slotStatus(103, geyser.SlotStatus_SLOT_PROCESSED), processed)
	if from := tracker.connect(); from != 0 {
		t.Errorf("a status alone is no position, but got %d", from)
	}
	tracker.observe(transaction(101), processed)
	tracker.observe(transaction(100), processed)
	if from := tracker.connect(); from != 100 {
		t.Errorf("from %d", from)
	}
	tracker = newTracker(90)
	tracker.observe(transaction(100), processed)
	if from := tracker.connect(); from != 90 {
		t.Errorf("from %d, and the application asked for 90", from)
	}
}

func TestABankInPartIsReportedOnceAndItsRestIsLeftOut(t *testing.T) {
	tracker := newTracker(0)
	see := func(update *geyser.SubscribeUpdate) bool { return tracker.observe(update, processed) }
	see(transaction(100))
	see(meta(100))
	see(slotStatus(100, geyser.SlotStatus_SLOT_CONFIRMED))
	see(transaction(102))
	see(transaction(101))
	if partial := tracker.disconnect(); !slices.Equal(partial, []BankRef{{101, 101}, {102, 102}}) {
		t.Fatalf("partial banks %v", partial)
	}
	tracker.connect() // From 100, so 101 and 102 come again.
	if !see(transaction(100)) || !see(transaction(101)) {
		t.Fatal("a replayed update was left out")
	}
	see(meta(101))
	// 100 was whole before, 101 is now, and 102 has not begun.
	if partial := tracker.disconnect(); len(partial) != 0 {
		t.Fatalf("partial banks %v", partial)
	}

	see(transaction(103))
	tracker.disconnect()
	tracker.lose(0, time.Now()) // At the live slot: 103 does not come again.
	if from := tracker.connect(); from != 0 {
		t.Fatalf("from %d", from)
	}
	if see(transaction(103)) || see(meta(103)) || !see(transaction(104)) {
		t.Fatal("only the rest of bank 103 is to be left out")
	}
}

func TestARefusedPositionMovesToTheOldestSlotAndThenToTheLiveOne(t *testing.T) {
	start := time.Now()
	tracker := newTracker(500)
	tracker.lose(700, start)
	if from := tracker.connect(); from != 710 {
		t.Fatalf("from %d", from)
	}
	tracker.lose(720, start.Add(2*time.Second))
	if from := tracker.connect(); from != 0 {
		t.Fatalf("the server is faster than the stream, but it goes on from %d", from)
	}
	tracker.lose(1000, start.Add(time.Minute))
	if from := tracker.connect(); from != 1010 {
		t.Fatalf("from %d", from)
	}
}

func TestBanksUpToAFinalizedSlotAreForgotten(t *testing.T) {
	tracker := newTracker(0)
	for slot := uint64(100); slot < 110; slot++ {
		tracker.observe(transaction(slot), processed)
		if slot%2 == 0 {
			tracker.observe(meta(slot), processed)
		}
	}
	tracker.observe(slotStatus(109, geyser.SlotStatus_SLOT_FINALIZED), processed)
	if len(tracker.open)+len(tracker.complete)+len(tracker.discarded) != 0 {
		t.Fatalf("%v", tracker)
	}
}

func TestFiltersOfTheStreamAreHidden(t *testing.T) {
	both := meta(100)
	both.Filters = append(both.Filters, "mine")
	if tracker := newTracker(0); tracker.observe(meta(99), processed) || !tracker.observe(both, processed) {
		t.Fatal("wrong updates are visible")
	}
	if !slices.Equal(both.Filters, []string{"mine"}) {
		t.Fatalf("filters %v", both.Filters)
	}
}
