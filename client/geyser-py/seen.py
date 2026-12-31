"""Tells a transaction that comes again."""

SLOTS = 300
"""How many slots to remember, about two minutes. After a reconnect the server sends the last
slots again, and those are fewer."""


class Seen:
    def __init__(self) -> None:
        self._signatures: set[bytes] = set()
        self._by_slot: dict[int, list[bytes]] = {}

    def add(self, slot: int, signature: bytes) -> bool:
        """Remembers a transaction. False if it was there already."""
        if signature in self._signatures:
            return False
        if slot not in self._by_slot:
            for old in [known for known in self._by_slot if known < slot - SLOTS]:
                self._signatures.difference_update(self._by_slot.pop(old))
            self._by_slot[slot] = []
        self._by_slot[slot].append(signature)
        self._signatures.add(signature)
        return True
