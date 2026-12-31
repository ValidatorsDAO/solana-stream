package main

import "testing"

func TestSeen(t *testing.T) {
	seen := newSeen()
	if !seen.add(1000, []byte("a")) || seen.add(1000, []byte("a")) || seen.add(1001, []byte("a")) {
		t.Error("a transaction is new once")
	}
	for slot := range uint64(10_000) {
		seen.add(1001+slot, []byte{byte(slot >> 8), byte(slot)})
	}
	if len(seen.signatures) != seenSlots+1 || len(seen.bySlot) != seenSlots+1 {
		t.Errorf("%d signatures of %d slots are kept", len(seen.signatures), len(seen.bySlot))
	}
}
