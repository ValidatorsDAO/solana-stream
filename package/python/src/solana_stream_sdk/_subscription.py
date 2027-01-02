"""What every subscription has: events that wait for the application, a beginning and an end."""

import asyncio
from collections import deque
from types import TracebackType
from typing import Generic, Self, TypeVar

BUFFER_BYTES = 64 << 20
"""How much may wait for the application, as bytes on the wire."""

E = TypeVar("E")


class Subscription(Generic[E]):
    def __init__(self) -> None:
        self._task: asyncio.Task[None] | None = None
        self._events: deque[tuple[E, int]] = deque()
        self._bytes = 0
        self._filled = asyncio.Event()
        self._emptied = asyncio.Event()
        self._end: BaseException | None = None
        self._closed = False

    async def __aenter__(self) -> Self:
        if self._task is not None:
            raise RuntimeError("the stream was opened before; subscribe again")
        self._task = asyncio.create_task(self._run(), name=f"solana-stream-sdk {self}")
        return self

    async def __aexit__(
        self,
        kind: type[BaseException] | None,
        error: BaseException | None,
        trace: TracebackType | None,
    ) -> None:
        await self.close()

    def __aiter__(self) -> Self:
        return self

    async def __anext__(self) -> E:
        if self._task is None:
            raise RuntimeError("open the stream first: async with subscribe_...(...) as stream")
        while not self._events or self._closed:
            if self._closed:
                raise StopAsyncIteration
            if self._end is not None:
                raise self._end
            self._filled.clear()
            await self._filled.wait()
        event, size = self._events.popleft()
        self._bytes -= size
        self._emptied.set()
        return event

    async def close(self) -> None:
        """Ends the stream. `async with` does it for you."""
        self._closed = True
        self._filled.set()
        self._events.clear()
        if self._task is not None:
            self._task.cancel()
            await asyncio.wait([self._task])

    async def _run(self) -> None:
        try:
            await self._connect_until_refused()
        except asyncio.CancelledError:
            raise
        except BaseException as error:
            # The application gets it after everything that arrived before.
            self._end = error
            self._filled.set()

    async def _connect_until_refused(self) -> None:
        """Makes one connection after the other, until there is no point in another one."""
        raise NotImplementedError

    def _full(self) -> bool:
        return self._bytes >= BUFFER_BYTES

    def _add(self, event: E, size: int = 0) -> None:
        self._events.append((event, size))
        self._bytes += size
        self._filled.set()
