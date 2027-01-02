"""Shreds over QUIC.

A transaction that fits comes in a datagram of its own, and a larger one in a stream of its own, so
that none has to wait for another.
"""

import asyncio
import contextlib
import socket
import struct
import warnings
from collections import defaultdict
from collections.abc import Callable, Coroutine
from functools import partial
from typing import Any, cast
from urllib.parse import urlsplit

import grpc

try:
    from aioquic.asyncio.client import connect
    from aioquic.asyncio.protocol import QuicConnectionProtocol
    from aioquic.quic import events
    from aioquic.quic.configuration import QuicConfiguration
except ImportError as error:
    raise ImportError('Shreds QUIC needs: pip install "solana-stream-sdk[quic]"') from error

from ._shreds import ShredsStream, ShredsTransaction
from .events import StreamError
from .proto import shredstream_pb2 as pb

# One of the root certificates that aioquic reads has the serial number 0. An application can do
# nothing about that, and would get this warning at every start.
warnings.filterwarnings(
    "ignore", message="Parsed a serial number which wasn't positive", module=r"aioquic\.tls"
)

PROTOCOL = "erpc-shreds-quic-v1"
CONNECT_SECONDS = 5.0
KEEP_ALIVE_SECONDS = 2.0
IDLE_SECONDS = 15.0

SOCKET_BYTES = 8 << 20
"""How much may wait in the socket while the application runs. Linux gives no more than
net.core.rmem_max."""

LARGE_TRANSACTIONS = 1024
"""How many of them may be on their way at once. A server drops what it cannot send, and a block
can bring hundreds together. aioquic allows 128."""

MAX_TOKEN_BYTES = 512
MAX_FILTER_BYTES = 48 << 10
MAX_TRANSACTION_BYTES = 16 << 10

REQUEST = struct.Struct("<4sB3xHI")
ANSWER = struct.Struct("<4sB3xH")
FRAME = struct.Struct("<BBQIHH")

CODES = {code.value[0]: code for code in grpc.StatusCode}


def reader(
    stream: ShredsStream,
    endpoint: str,
    token: str | None,
    request: pb.SubscribeEntriesRequest | None,
    root_certificates: bytes | None,
) -> Callable[[], Coroutine[Any, Any, None]]:
    """Returns what makes one connection, and reads it to its end."""
    host, port = parse_endpoint(endpoint)
    create = partial(Client, stream, encode_request(token, request))

    async def read() -> None:
        configuration = QuicConfiguration(
            alpn_protocols=[PROTOCOL],
            cadata=root_certificates,
            idle_timeout=IDLE_SECONDS,
            max_datagram_frame_size=65535,
        )
        connection = connect(
            host,
            port,
            configuration=configuration,
            create_protocol=create,
            # The client hears by itself how the handshake ends.
            wait_connected=False,
        )
        client: Client | None = None
        try:
            async with asyncio.timeout(CONNECT_SECONDS) as limit, connection as protocol:
                client = cast(Client, protocol)
                client.transmit()
                await client.answered.wait()
                limit.reschedule(None)
                await client.keep_alive()
        except TimeoutError:
            message = "the server does not answer"
            raise StreamError(grpc.StatusCode.UNAVAILABLE, message) from None
        except OSError as error:
            raise StreamError(grpc.StatusCode.UNAVAILABLE, str(error)) from None
        finally:
            # aioquic leaves it open when this task is cancelled while the connection ends.
            if client is not None and client.transport is not None:
                client.transport.close()

    return read


def parse_endpoint(endpoint: str) -> tuple[str, int]:
    """An error does not repeat the endpoint, because some have a token in them."""
    try:
        parsed = urlsplit(endpoint.strip())
        # A name such as a..b raises this error too. Otherwise it would come up in the connection.
        host, port = (parsed.hostname or "").encode("idna").decode(), parsed.port
    except ValueError:
        host, port = "", None
    if not host:
        raise ValueError("the endpoint must be a URL such as quic://host")
    if parsed.path.strip("/") or parsed.query or parsed.fragment or parsed.username is not None:
        raise ValueError("the endpoint must have only a host and a port; a token goes into x_token")
    return host, port or 443


def encode_request(token: str | None, request: pb.SubscribeEntriesRequest | None) -> bytes:
    """What a client sends first: its token and its filters."""
    secret = (token or "").encode()
    if len(secret) > MAX_TOKEN_BYTES:
        raise ValueError(f"the token is longer than {MAX_TOKEN_BYTES} bytes")
    filters = request.SerializeToString() if request is not None else b""
    if len(filters) > MAX_FILTER_BYTES:
        raise ValueError(f"the filters are larger than {MAX_FILTER_BYTES >> 10} KiB")
    flags = bool(secret) | (request is not None) << 1
    return REQUEST.pack(b"SQ01", flags, len(secret), len(filters)) + secret + filters


class Client(QuicConnectionProtocol):
    """One connection: sends the request, and hands what arrives to the stream."""

    def __init__(self, stream: ShredsStream, request: bytes, *args: Any, **options: Any) -> None:
        super().__init__(*args, **options)
        self.answered = asyncio.Event()
        """The server took the request, or the connection ended."""
        self.transport: asyncio.BaseTransport | None = None
        self._ended: asyncio.Future[StreamError] = self._loop.create_future()
        self._stream = stream
        self._request = request
        self._control = -1
        self._parts: defaultdict[int, bytearray] = defaultdict(bytearray)
        """What arrived of each QUIC stream that is not complete."""
        # aioquic has no setting for it, and tells the server when it connects, after this.
        streams = self.quic_connection._local_max_streams_uni
        streams.value = streams.sent = LARGE_TRANSACTIONS

    async def keep_alive(self) -> None:
        """Waits for the end of the connection, and raises why it ended."""
        while not self._ended.done():
            self.quic_connection.send_ping(0)
            self.transmit()
            await asyncio.wait([self._ended], timeout=KEEP_ALIVE_SECONDS)
        raise self._ended.result()

    def connection_made(self, transport: asyncio.BaseTransport) -> None:
        super().connection_made(transport)
        self.transport = transport
        with contextlib.suppress(OSError):
            transport.get_extra_info("socket").setsockopt(
                socket.SOL_SOCKET, socket.SO_RCVBUF, SOCKET_BYTES
            )

    def quic_event_received(self, event: events.QuicEvent) -> None:
        match event:
            case events.DatagramFrameReceived(data=data):
                self._transaction(data)
            case events.StreamDataReceived(stream_id=number):
                part = self._parts[number]
                part += event.data
                if len(part) > FRAME.size + MAX_TRANSACTION_BYTES:
                    self._not_shreds()
                elif event.end_stream:
                    del self._parts[number]
                    if number == self._control:
                        self._answer(bytes(part))
                    else:
                        self._transaction(bytes(part))
            case events.StreamReset(stream_id=number):
                self._parts.pop(number, None)
                if number == self._control:
                    self._not_shreds()
                else:
                    self._stream.lose()
            case events.HandshakeCompleted():
                quic = self.quic_connection
                self._control = quic.get_next_available_stream_id()
                quic.send_stream_data(self._control, self._request, end_stream=True)
            case events.ConnectionTerminated(reason_phrase=reason):
                self._end(grpc.StatusCode.UNAVAILABLE, reason or "the server ended the stream")

    def _answer(self, answer: bytes) -> None:
        """A refusal has the number of a gRPC status."""
        if len(answer) < ANSWER.size or not answer.startswith(b"SQA1"):
            return self._not_shreds()
        _, code, length = ANSWER.unpack_from(answer)
        if code:
            text = answer[ANSWER.size :][:length].decode(errors="replace")
            return self._end(CODES.get(code, grpc.StatusCode.UNKNOWN), text)
        self._stream.started()
        self.answered.set()

    def _transaction(self, frame: bytes) -> None:
        self._stream.alive()
        raw = frame[FRAME.size :]
        if raw:
            version, flags, slot, entry, index, length = FRAME.unpack_from(frame)
            if version == 1 and length == len(raw):
                vote = bool(flags & 4)
                self._stream.add(ShredsTransaction(slot, entry, index, vote, raw))
                return
        self._not_shreds()

    def _not_shreds(self) -> None:
        self._end(grpc.StatusCode.INTERNAL, "the server sent something that is not Shreds QUIC")

    def _end(self, code: grpc.StatusCode, message: str) -> None:
        if not self._ended.done():
            self._ended.set_result(StreamError(code, message))
        self.answered.set()
