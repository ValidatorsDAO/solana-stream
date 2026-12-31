"""Where a stream goes on after a cut, and what the cut left in part."""

from .events import BankRef
from .proto import geyser_pb2 as pb

RECONNECT_FILTER = "__reconn"
"""The name of the filters that the stream adds to each request, to know which banks are whole
and which slots are confirmed. The Rust and Node.js clients use the same name."""

OLDEST_SLOT_MARGIN = 10
"""How far above the oldest slot of a server the stream goes on. The oldest ones are about to go."""

CHASE_SECONDS = 30.0
"""How soon a position has to be refused again to say that the server drops slots faster than the
stream gets to them."""

_CONTENT = frozenset(("transaction", "account", "transaction_status", "entry"))
_WHOLE = frozenset(("block", "block_footer", "block_meta"))


class Tracker:
    """Follows a subscription over all its connections.

    A server sends the block, the block footer and the block meta of a bank after everything else
    in it. So a bank is whole when one of them has arrived.
    """

    def __init__(self, start: int | None) -> None:
        self._start = start
        """Where the stream starts when nothing is settled. None is the live slot."""
        self._settled: int | None = None
        """The last slot whose updates have all been sent."""
        self._first: int | None = None
        """The lowest slot that arrived."""
        self._finalized = -1
        """Banks up to this slot are whole or dead."""
        self._lost_at: float | None = None
        self._open: set[BankRef] = set()
        """Something of the bank has arrived, and it is not whole."""
        self._complete: set[BankRef] = set()
        """Whole. A replay sends them again, and a cut in it leaves nothing in part."""
        self._discarded: set[BankRef] = set()
        """Reported as partial, and not sent again. What still comes is left out."""
        self.sealed = 0
        """How many banks became whole, repeated ones included."""

    @property
    def from_slot(self) -> int | None:
        """Where the next connection starts. None is the live slot."""
        for slot in (self._settled, self._start):
            if slot is not None:
                return slot
        return self._first

    def observe(self, kind: str | None, update: pb.SubscribeUpdate, commitment: int) -> bool:
        """Takes note of an update and says whether the application gets it.

        The filters of the stream are gone from it afterwards.
        """
        visible = True
        if RECONNECT_FILTER in update.filters:
            update.filters.remove(RECONNECT_FILTER)
            visible = len(update.filters) > 0

        if kind == "slot" and update.slot.status != pb.SLOT_CREATED_BANK:
            self._observe_status(update.slot, commitment)
            return visible
        whole = kind in _WHOLE
        if not whole and kind not in _CONTENT and kind != "slot":
            return visible
        content = getattr(update, kind or "")
        if kind in ("account", "slot") and not content.HasField("bank_id"):
            # An account without a bank is from the start of the validator.
            return visible
        bank = BankRef(content.slot, content.bank_id)
        if bank in self._discarded:
            return False
        if self._first is None or bank.slot < self._first:
            self._first = bank.slot
        if whole:
            self.sealed += 1
            self._open.discard(bank)
        if bank.slot > self._finalized:
            if whole:
                self._complete.add(bank)
            elif visible and bank not in self._complete:
                self._open.add(bank)
        return visible

    def _observe_status(self, slot: pb.SubscribeUpdateSlot, commitment: int) -> None:
        """Moves the position.

        The statuses of a slot arrive at every commitment, and updates only at the one of the
        request. With finalized updates, a confirmed slot is about 30 slots ahead of them, and a
        stream that went on from there would leave those out.
        """
        finalized = slot.status == pb.SLOT_FINALIZED
        if finalized or (slot.status == pb.SLOT_CONFIRMED and commitment != pb.FINALIZED):
            self._settled = max(self._settled or 0, slot.slot)
        if finalized and slot.slot > self._finalized:
            self._finalized = slot.slot
            for banks in (self._open, self._complete, self._discarded):
                banks.difference_update([bank for bank in banks if bank.slot <= slot.slot])

    def disconnect(self) -> tuple[BankRef, ...]:
        """The banks that the connection left in part.

        Until `connect` says that they come again, they count as discarded.
        """
        partial = tuple(sorted(self._open))
        self._discarded |= self._open
        self._open.clear()
        return partial

    def connect(self) -> int | None:
        """Where the new connection starts. The server sends the banks from there on again."""
        start = self.from_slot
        if start is not None:
            self._discarded = {bank for bank in self._discarded if bank.slot < start}
        return start

    def lose(self, oldest: int | None, now: float) -> None:
        """Gives up a position that the server refused.

        The stream goes on from the oldest slot of the server, or at the live one if it named none
        or drops slots too fast.
        """
        chasing = self._lost_at is not None and now - self._lost_at < CHASE_SECONDS
        self._lost_at = now
        self._settled = self._first = None
        self._start = None if oldest is None or chasing else oldest + OLDEST_SLOT_MARGIN
