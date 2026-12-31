"""What the application asks for, and how it gets to the server."""

import asyncio
from collections.abc import AsyncIterator

from ._tracker import RECONNECT_FILTER
from .proto import geyser_pb2 as pb

_FILTERS = (
    "accounts",
    "slots",
    "transactions",
    "transactions_status",
    "blocks",
    "blocks_meta",
    "entry",
    "block_footer",
)


class Requests:
    """Keeps the newest request, and sends it to the connection that is open."""

    def __init__(self, request: pb.SubscribeRequest) -> None:
        self.changed = False
        """The request was replaced while the connection was open."""
        self._queue: asyncio.Queue[pb.SubscribeRequest | None] | None = None
        self.set(request)

    def set(self, request: pb.SubscribeRequest) -> None:
        names = [name for field in _FILTERS for name in getattr(request, field)]
        if not names:
            raise ValueError("the request has no filter, so no update would arrive")
        if RECONNECT_FILTER in names:
            raise ValueError(f"the filter name {RECONNECT_FILTER} is taken by the stream itself")
        latest = pb.SubscribeRequest()
        latest.CopyFrom(request)
        latest.ClearField("from_slot")
        latest.ClearField("ping")
        latest.slots[RECONNECT_FILTER].filter_by_commitment = False
        latest.slots[RECONNECT_FILTER].interslot_updates = False
        latest.blocks_meta[RECONNECT_FILTER].SetInParent()
        self._latest = latest
        self.commitment: int = latest.commitment
        if self._queue is not None:
            self.changed = True
            self._queue.put_nowait(latest)

    def open(self, start: int | None) -> AsyncIterator[pb.SubscribeRequest]:
        """The requests of a new connection, which starts at a slot or at the live one (None).

        A server takes the slot only from the first request.
        """
        first = pb.SubscribeRequest()
        first.CopyFrom(self._latest)
        if start is not None:
            first.from_slot = start
        self.changed = False
        self._queue = asyncio.Queue()
        self._queue.put_nowait(first)
        return self._read(self._queue)

    @staticmethod
    async def _read(
        queue: asyncio.Queue[pb.SubscribeRequest | None],
    ) -> AsyncIterator[pb.SubscribeRequest]:
        while (request := await queue.get()) is not None:
            yield request

    def pong(self) -> None:
        """Answers a ping. Some proxies close a connection whose client is silent."""
        if self._queue is not None:
            self._queue.put_nowait(pb.SubscribeRequest(ping=pb.SubscribeRequestPing(id=1)))

    def close(self) -> None:
        if self._queue is not None:
            self._queue.put_nowait(None)
            self._queue = None
