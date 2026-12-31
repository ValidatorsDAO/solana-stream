package main

// seenSlots is how many slots to remember, about two minutes. After a reconnect the server sends
// the last slots again, and those are fewer.
const seenSlots = 300

// seen tells a transaction that comes again.
type seen struct {
	signatures map[string]bool
	bySlot     map[uint64][]string
}

func newSeen() *seen {
	return &seen{signatures: map[string]bool{}, bySlot: map[uint64][]string{}}
}

// add remembers a transaction. It returns false if it was there already.
func (s *seen) add(slot uint64, signature []byte) bool {
	key := string(signature)
	if s.signatures[key] {
		return false
	}
	if _, ok := s.bySlot[slot]; !ok {
		for old, signatures := range s.bySlot {
			if old+seenSlots < slot {
				for _, signature := range signatures {
					delete(s.signatures, signature)
				}
				delete(s.bySlot, old)
			}
		}
	}
	s.signatures[key] = true
	s.bySlot[slot] = append(s.bySlot[slot], key)
	return true
}
