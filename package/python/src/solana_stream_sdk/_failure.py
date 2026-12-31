"""Whether a stream connects again, and when."""

import re
from dataclasses import dataclass

from grpc import StatusCode

from .events import GeyserError

FIRST_DELAY = 0.1
MAX_DELAY = 30.0

REFUSAL_SECONDS = 120.0
"""How long a server may refuse a request that it took before. It can still count the old
connection against a limit, or be starting up."""

_REFUSALS = frozenset(
    (
        StatusCode.INVALID_ARGUMENT,
        StatusCode.NOT_FOUND,
        StatusCode.PERMISSION_DENIED,
        StatusCode.RESOURCE_EXHAUSTED,
        StatusCode.FAILED_PRECONDITION,
        StatusCode.OUT_OF_RANGE,
        StatusCode.UNIMPLEMENTED,
        StatusCode.UNAUTHENTICATED,
    )
)
"""The server gives the same answer when it gets the same request again."""

# The status code of a refused position differs between servers and between their versions, so the
# words decide. The groups are the oldest slot that the server has.
_REFUSED_POSITION = re.compile(
    r"is not available, last available: (\d+)"  # Yellowstone gRPC
    r"|first available slot: (\d+)"  # Richat
    r"|from_slot is not supported"  # Yellowstone gRPC that keeps no slots
    r"|failed to get replay position for slot"
    r"|replay `from_slot` available only for"
    r"|blocks are not possible to replay"
)


@dataclass(slots=True)
class Outcome:
    """How a connection went."""

    error: GeyserError
    started: bool = False
    """The server sent something. Yellowstone sends a ping at once."""
    accepted: bool = False
    """It sent more than pings, so it takes the request."""
    changed: bool = False
    """The application changed the request while it was open."""
    moved: bool = False
    """The server refused the position, and the next connection has another one."""


@dataclass(slots=True)
class Retries:
    limit: int | None = None
    _failed: int = 0
    """Connections in a row that brought no whole bank."""
    _accepted: bool = False
    _refused_since: float | None = None

    def next(self, end: Outcome, progress: bool, now: float) -> float | None:
        """How long to wait for the next connection, or None to give up."""
        if progress:
            self._failed = 0
        if end.accepted:
            self._accepted = True
            self._refused_since = None
        if end.moved or end.error.code not in _REFUSALS:
            self._refused_since = None
        elif not self._accepted or end.changed:
            return None
        elif self._refused_since is None:
            self._refused_since = now
        elif now - self._refused_since >= REFUSAL_SECONDS:
            return None
        if self.limit is not None and self._failed >= self.limit:
            return None
        delay = min(FIRST_DELAY * 2 ** min(self._failed, 10), MAX_DELAY)
        if end.moved:
            # The server works, and its oldest slot is gone in a few seconds.
            delay = FIRST_DELAY
        self._failed += 1
        return float(delay)


def refused_position(end: Outcome) -> tuple[bool, int | None]:
    """Whether the server cannot start at the slot it was asked for, and the oldest one it has."""
    code, message = end.error.code, end.error.message
    match = _REFUSED_POSITION.search(message)
    if match:
        oldest = match[1] or match[2]
        return True, int(oldest) if oldest else None
    if message in ("lagged", "closed"):
        # Richat, to a client that reads too slowly.
        return False, None
    # LaserStream has a code of its own for it. ERPC has words of its own, and like any refused
    # position, they come before the first update.
    out_of_range = code is StatusCode.OUT_OF_RANGE and not end.accepted
    return code is StatusCode.DATA_LOSS or out_of_range, None
