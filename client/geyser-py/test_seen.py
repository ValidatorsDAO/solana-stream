from seen import SLOTS, Seen


def test_seen() -> None:
    seen = Seen()
    assert seen.add(1000, b"a")
    assert not seen.add(1000, b"a")
    assert not seen.add(1001, b"a")
    for slot in range(1001, 11_001):
        seen.add(slot, slot.to_bytes(8))
    assert len(seen._signatures) == len(seen._by_slot) == SLOTS + 1
