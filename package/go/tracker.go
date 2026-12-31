package solanastream

import (
	"cmp"
	"maps"
	"slices"
	"time"

	"github.com/ValidatorsDAO/solana-stream/package/go/geyser"
)

const (
	// reconnectFilter is the name of the filters that the stream adds to each request, to know
	// which banks are whole and which slots are confirmed. The Rust and Node.js clients use
	// the same name.
	reconnectFilter = "__reconn"

	// oldestSlotMargin is how far above the oldest slot of a server the stream goes on. The
	// oldest ones are about to go.
	oldestSlotMargin = 10

	// chaseTime is how soon a position has to be refused again to say that the server drops
	// slots faster than the stream gets to them.
	chaseTime = 30 * time.Second
)

type banks map[BankRef]struct{}

// tracker follows a subscription over all its connections. It knows where the next one starts
// and which banks the application has in part.
//
// A server sends the block, the block footer and the block meta of a bank after everything
// else in it. So a bank is whole when one of them has arrived.
type tracker struct {
	open      banks // Something of the bank has arrived, and it is not whole.
	complete  banks // Whole. A replay sends them again, and a cut in it leaves nothing in part.
	discarded banks // Reported as partial, and not sent again. What still comes is left out.

	settled   uint64 // The last slot whose updates have all been sent. 0 when there is none.
	finalized uint64 // Banks up to this slot are whole or dead.
	start     uint64 // Where the stream starts when nothing is settled. 0 is the live slot.
	first     uint64 // The lowest slot that arrived.
	sealed    int    // How many banks became whole, repeated ones included.
	lostAt    time.Time
}

func newTracker(start uint64) *tracker {
	return &tracker{open: banks{}, complete: banks{}, discarded: banks{}, start: start}
}

// fromSlot is where the next connection starts. 0 is the live slot.
func (t *tracker) fromSlot() uint64 {
	return cmp.Or(t.settled, t.start, t.first)
}

// observe takes note of an update and says whether the application gets it. The filters of the
// stream are gone from it afterwards.
func (t *tracker) observe(update *geyser.SubscribeUpdate, commitment geyser.CommitmentLevel) bool {
	names := len(update.Filters)
	update.Filters = slices.DeleteFunc(update.Filters, func(name string) bool { return name == reconnectFilter })
	visible := names == 0 || len(update.Filters) > 0

	if slot, ok := update.UpdateOneof.(*geyser.SubscribeUpdate_Slot); ok && slot.Slot.Status != geyser.SlotStatus_SLOT_CREATED_BANK {
		t.observeStatus(slot.Slot, commitment)
		return visible
	}
	bank, whole, ok := bankOf(update)
	if !ok {
		return visible
	}
	if _, gone := t.discarded[bank]; gone {
		return false
	}
	if t.first == 0 || bank.Slot < t.first {
		t.first = bank.Slot
	}
	if whole {
		t.sealed++
		delete(t.open, bank)
	}
	if bank.Slot <= t.finalized {
		return visible
	}
	if _, known := t.complete[bank]; whole {
		t.complete[bank] = struct{}{}
	} else if visible && !known {
		t.open[bank] = struct{}{}
	}
	return visible
}

// observeStatus moves the position. The statuses of a slot arrive at every commitment, and
// updates only at the one of the request. With finalized updates, a confirmed slot is about 30
// slots ahead of them, and a stream that went on from there would leave those out.
func (t *tracker) observeStatus(slot *geyser.SubscribeUpdateSlot, commitment geyser.CommitmentLevel) {
	switch slot.Status {
	case geyser.SlotStatus_SLOT_CONFIRMED:
		if commitment != geyser.CommitmentLevel_FINALIZED {
			t.settled = max(t.settled, slot.Slot)
		}
	case geyser.SlotStatus_SLOT_FINALIZED:
		t.settled = max(t.settled, slot.Slot)
		if slot.Slot > t.finalized {
			t.finalized = slot.Slot
			for _, set := range []banks{t.open, t.complete, t.discarded} {
				maps.DeleteFunc(set, func(bank BankRef, _ struct{}) bool { return bank.Slot <= slot.Slot })
			}
		}
	}
}

// disconnect returns the banks that the connection left in part. Until connect says that they
// come again, they count as discarded.
func (t *tracker) disconnect() []BankRef {
	partial := slices.SortedFunc(maps.Keys(t.open), func(a, b BankRef) int {
		return cmp.Or(cmp.Compare(a.Slot, b.Slot), cmp.Compare(a.BankID, b.BankID))
	})
	maps.Copy(t.discarded, t.open)
	clear(t.open)
	return partial
}

// connect returns where the new connection starts. The server sends the banks from there on
// again.
func (t *tracker) connect() uint64 {
	from := t.fromSlot()
	if from != 0 {
		maps.DeleteFunc(t.discarded, func(bank BankRef, _ struct{}) bool { return bank.Slot >= from })
	}
	return from
}

// lose gives up a position that the server refused. The stream goes on from the oldest slot of
// the server, or at the live one if it named none or drops slots too fast.
func (t *tracker) lose(oldest uint64, now time.Time) {
	chasing := !t.lostAt.IsZero() && now.Sub(t.lostAt) < chaseTime
	t.lostAt = now
	t.settled, t.start, t.first = 0, 0, 0
	if oldest != 0 && !chasing {
		t.start = oldest + oldestSlotMargin
	}
}

// bankOf returns the bank of an update, and whether the update says that it is whole.
func bankOf(update *geyser.SubscribeUpdate) (bank BankRef, whole, ok bool) {
	switch u := update.UpdateOneof.(type) {
	case *geyser.SubscribeUpdate_Transaction:
		return BankRef{u.Transaction.Slot, u.Transaction.BankId}, false, true
	case *geyser.SubscribeUpdate_Account:
		// Without a bank, it is from the start of the validator.
		return BankRef{u.Account.Slot, u.Account.GetBankId()}, false, u.Account.BankId != nil
	case *geyser.SubscribeUpdate_TransactionStatus:
		return BankRef{u.TransactionStatus.Slot, u.TransactionStatus.BankId}, false, true
	case *geyser.SubscribeUpdate_Entry:
		return BankRef{u.Entry.Slot, u.Entry.BankId}, false, true
	case *geyser.SubscribeUpdate_Slot:
		return BankRef{u.Slot.Slot, u.Slot.GetBankId()}, false, u.Slot.BankId != nil
	case *geyser.SubscribeUpdate_Block:
		return BankRef{u.Block.Slot, u.Block.BankId}, true, true
	case *geyser.SubscribeUpdate_BlockFooter:
		return BankRef{u.BlockFooter.Slot, u.BlockFooter.BankId}, true, true
	case *geyser.SubscribeUpdate_BlockMeta:
		return BankRef{u.BlockMeta.Slot, u.BlockMeta.BankId}, true, true
	}
	return BankRef{}, false, false
}
