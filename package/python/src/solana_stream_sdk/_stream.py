"""A Geyser subscription that keeps going."""

import asyncio
import time
from collections.abc import Sequence
from typing import Any, TypeAlias

import grpc

from ._connection import Connection, Watchdog, parse_endpoint
from ._failure import Outcome, Retries, refused_position
from ._requests import Requests
from ._subscription import Subscription
from ._tracker import Tracker
from .events import Disconnected, StreamError, UpdatesLost
from .proto import geyser_pb2 as pb

METHOD = "/geyser.Geyser/Subscribe"

Event: TypeAlias = pb.SubscribeUpdate | Disconnected | UpdatesLost


class GeyserStream(Subscription[Event]):
    """An open subscription. `subscribe_geyser` makes it."""

    def __init__(
        self,
        endpoint: str,
        request: pb.SubscribeRequest,
        *,
        x_token: str | None = None,
        idle_timeout: float | None = 30.0,
        max_retries: int | None = None,
        channel_options: Sequence[tuple[str, Any]] = (),
    ) -> None:
        super().__init__()
        self._target, self._tls = parse_endpoint(endpoint)
        self._token = (x_token or "").strip() or None
        self._idle_timeout = idle_timeout
        self._options = tuple(channel_options)
        self._requests = Requests(request)
        self._retries = Retries(max_retries)
        self._tracker = Tracker(request.from_slot if request.HasField("from_slot") else None)
        self._lost: UpdatesLost | None = None

    def set_request(self, request: pb.SubscribeRequest) -> None:
        """Replaces the filters of the open stream, without a new connection.

        Updates of the old ones can still come for a moment. `from_slot` has no effect here.
        """
        self._requests.set(request)

    async def _connect_until_refused(self) -> None:
        tracker = self._tracker
        while True:
            sealed = tracker.sealed
            start = tracker.connect()
            end = await self._receive(start)

            partial = tracker.disconnect()
            now = time.monotonic()
            refused, oldest = refused_position(end)
            if refused and start is not None:
                tracker.lose(oldest, now)
                self._lost = UpdatesLost(tracker.from_slot)
                end.moved = True
            elif end.started and tracker.from_slot is None:
                # Nobody knows where the stream was.
                self._lost = UpdatesLost(None)

            delay = self._retries.next(end, tracker.sealed > sealed, now)
            if delay is None:
                raise end.error
            await self._put(Disconnected(partial, tracker.from_slot, end.error))
            await asyncio.sleep(delay)

    async def _receive(self, start: int | None) -> Outcome:
        """Reads one connection to its end."""
        requests = self._requests
        connection = Connection(
            METHOD,
            self._target,
            tls=self._tls,
            token=self._token,
            options=self._options,
            requests=requests.open(start),
        )
        silence = StreamError(
            grpc.StatusCode.DEADLINE_EXCEEDED,
            f"nothing received for {self._idle_timeout} s, not even a ping",
        )
        started = accepted = False
        try:
            with Watchdog(self._idle_timeout, lambda: connection.end(silence)) as watchdog:
                while True:
                    data = await connection.read()
                    watchdog.quiet = 0
                    started = True
                    update = pb.SubscribeUpdate.FromString(data)
                    kind = update.WhichOneof("update_oneof")
                    # The time that the application takes to make room is no silence of the server.
                    watchdog.paused = self._full()
                    if self._lost is not None:
                        # Told now, and not at the cut. What the application loads must not be
                        # older than where the stream goes on.
                        await self._put(self._lost)
                        self._lost = None
                    if kind == "ping":
                        requests.pong()
                    elif kind != "pong":
                        accepted = True
                        if self._tracker.observe(kind, update, requests.commitment):
                            await self._put(update, len(data))
                    watchdog.paused = False
        except StreamError as error:
            return Outcome(error, started, accepted, requests.changed)
        finally:
            requests.close()
            await connection.close()

    async def _put(self, event: Event, size: int = 0) -> None:
        """Adds an event once there is room for it. Until then, the server has to wait."""
        while self._full():
            self._emptied.clear()
            await self._emptied.wait()
        self._add(event, size)


def subscribe_geyser(
    endpoint: str,
    request: pb.SubscribeRequest,
    *,
    x_token: str | None = None,
    idle_timeout: float | None = 30.0,
    max_retries: int | None = None,
    channel_options: Sequence[tuple[str, Any]] = (),
) -> GeyserStream:
    """Subscribes to a Yellowstone gRPC server, and keeps the stream going.

        async with subscribe_geyser(endpoint, request) as stream:
            async for event in stream:
                ...

    An event is a `SubscribeUpdate`, a `Disconnected` or an `UpdatesLost`. The stream connects
    again after a cut or a silence and goes on where it stopped, so an update can come more than
    once. It ends with a `StreamError` when the server refuses the request.

    Take your time with an event: the stream does not drop any. If you are slower than the updates
    for long, the server ends the connection, and the stream goes on where it was, or says that
    updates are lost.

    - `endpoint`: http://host:port, or https://host:port for TLS.
    - `x_token`: the token that your provider gave you, if it uses one.
    - `idle_timeout`: connect again when nothing arrived for this many seconds. A server sends a
      ping every 10 seconds, so keep it above 20. With None, a connection that died without a word
      goes unnoticed.
    - `max_retries`: how many times in a row to connect again without getting anywhere, before the
      stream ends with the error. None is no limit.
    - `channel_options`: options of gRPC, added to the ones of the SDK.
    """
    return GeyserStream(
        endpoint,
        request,
        x_token=x_token,
        idle_timeout=idle_timeout,
        max_retries=max_retries,
        channel_options=channel_options,
    )
