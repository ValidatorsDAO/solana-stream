"""One gRPC connection, and what tells that it is dead."""

import asyncio
from collections.abc import AsyncIterator, Awaitable, Callable, Sequence
from types import TracebackType
from typing import Any, Self
from urllib.parse import urlsplit

import grpc
import grpc.aio
from google.protobuf.message import Message

from .events import StreamError

OPTIONS: tuple[tuple[str, Any], ...] = (
    # How much the server may send ahead of the application. The default, 64 KiB, stops a busy
    # stream at every round trip.
    ("grpc.http2.lookahead_bytes", 16 << 20),
    # The largest update to take. The default is 4 MiB, and a block can be larger.
    ("grpc.max_receive_message_length", 64 << 20),
    # A new channel is a new connection. By default gRPC takes the one of an old channel with the
    # same address, and that one can be dead without gRPC knowing it.
    ("grpc.use_local_subchannel_pool", 1),
)

CHECKS = 10


def parse_endpoint(endpoint: str) -> tuple[str, bool]:
    """Where to connect, and whether with TLS.

    An error does not repeat the endpoint, because some have a token in them.
    """
    try:
        parsed = urlsplit(endpoint.strip())
        host, port = parsed.hostname, parsed.port
    except ValueError:
        host = port = None
    if not host or parsed.scheme not in ("http", "https"):
        raise ValueError("the endpoint must be a URL such as http://host:10000 or https://host")
    if parsed.path.strip("/") or parsed.query or parsed.fragment or parsed.username is not None:
        raise ValueError("the endpoint must have only a host and a port; a token goes into x_token")
    tls = parsed.scheme == "https"
    return f"{f'[{host}]' if ':' in host else host}:{port or (443 if tls else 80)}", tls


class Watchdog:
    """Calls `silent` once nothing was heard for `timeout` seconds, at most a tenth later.

    It counts checks and does not look at a clock. An application that blocks the event loop makes
    one check late, and is not taken for a silence of the server.
    """

    def __init__(self, timeout: float | None, silent: Callable[[], object]) -> None:
        self.quiet = 0
        """Set it to 0 when something arrives."""
        self.paused = False
        self._silent = silent
        self._interval = timeout / CHECKS if timeout else None
        self._timer: asyncio.TimerHandle | None = None

    def __enter__(self) -> Self:
        if self._interval is not None:
            self._timer = asyncio.get_running_loop().call_later(self._interval, self._check)
        return self

    def __exit__(
        self,
        kind: type[BaseException] | None,
        error: BaseException | None,
        trace: TracebackType | None,
    ) -> None:
        if self._timer is not None:
            self._timer.cancel()

    def _check(self) -> None:
        assert self._interval is not None
        self.quiet = 0 if self.paused else self.quiet + 1
        # What arrived last came at any time before the first quiet check.
        if self.quiet > CHECKS:
            self._silent()
        else:
            self._timer = asyncio.get_running_loop().call_later(self._interval, self._check)


class Connection:
    """Reads the updates of one subscription, on a connection of its own."""

    def __init__(
        self,
        method: str,
        target: str,
        *,
        tls: bool,
        token: str | None,
        requests: AsyncIterator[Message],
        options: Sequence[tuple[str, Any]] = (),
        root_certificates: bytes | None = None,
    ) -> None:
        options = (*OPTIONS, *options)
        if tls:
            credentials = grpc.ssl_channel_credentials(root_certificates)
            self._channel = grpc.aio.secure_channel(target, credentials, options)
        else:
            self._channel = grpc.aio.insecure_channel(target, options)
        # Without a deserializer the updates come as bytes, and their length is known.
        subscribe: grpc.aio.StreamStreamMultiCallable[Any, Any] = self._channel.stream_stream(
            method, request_serializer=lambda message: message.SerializeToString()
        )
        self._call = subscribe(requests, metadata=(("x-token", token),) if token else None)
        self._ended: StreamError | None = None

    def end(self, error: StreamError) -> None:
        """Makes `read` raise this error."""
        self._ended = self._ended or error
        self._call.cancel()

    async def answered(self) -> bool:
        """Waits for the headers of the server, and says whether it takes the request. When it
        refuses it, they come with the end of the call."""
        await self._wait(self._call.initial_metadata())
        return not self._call.done()

    async def read(self) -> bytes:
        """The next update as it is on the wire. Raises StreamError when there is none."""
        data = await self._wait(self._call.read())
        if isinstance(data, bytes):
            return data
        raise self._ended or StreamError(grpc.StatusCode.UNAVAILABLE, "the server ended the stream")

    async def _wait(self, answer: Awaitable[Any]) -> Any:
        try:
            return await answer
        except grpc.aio.AioRpcError as error:
            raise self._ended or StreamError(error.code(), error.details() or "") from None
        except asyncio.CancelledError:
            # Either `end` cancelled the call, or somebody cancelled this task.
            task = asyncio.current_task()
            if self._ended is None or (task is not None and task.cancelling()):
                raise
            raise self._ended from None

    async def close(self) -> None:
        await self._channel.close()
