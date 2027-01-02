"""A subscription to Shreds: transactions as the leader sends them out."""

import asyncio
import math
import time
from collections.abc import AsyncIterator, Iterable
from dataclasses import dataclass, field
from typing import TypeAlias

import grpc

from ._connection import Connection, Watchdog, parse_endpoint
from ._failure import MAX_DELAY, REFUSALS, Outcome, Retries
from ._subscription import Subscription
from ._transaction import Transaction, decode_entries, decode_transaction, first_signature
from .events import Disconnected, StreamError, UpdatesLost
from .proto import shredstream_pb2 as pb

METHOD = "/shredstream.ShredstreamProxy/SubscribeEntries"

# Vote111111111111111111111111111111111111111
VOTE_PROGRAM = bytes.fromhex("0761481d357474bb7c4d7624ebd3bdb3d8355e73d11043fc0da3538000000000")


@dataclass(frozen=True, slots=True)
class ShredsTransaction:
    """A transaction as the leader sent it out, before it ran.

    Nobody knows yet whether it succeeds, or whether its block becomes part of the chain.
    """

    slot: int
    entry_index: int
    """The entry in its batch."""
    index: int
    """The place in the entry."""
    vote: bool
    """It is a vote of a validator."""
    raw: bytes
    """The transaction in the wire format of Solana."""
    _decoded: Transaction | None = field(default=None, repr=False, compare=False)

    @property
    def signature(self) -> bytes:
        """The first signature, which names the transaction. `base58` writes it the usual way."""
        return first_signature(self.raw)

    def decode(self) -> Transaction:
        """Reads the accounts and the instructions. Raises ValueError if it is no transaction."""
        return self._decoded or decode_transaction(self.raw)


ShredsEvent: TypeAlias = ShredsTransaction | Disconnected | UpdatesLost


def shreds_for(addresses: Iterable[str]) -> pb.SubscribeEntriesRequest:
    """Asks for the transactions that name at least one of these addresses.

    An address in a lookup table is not in a transaction itself, so the server does not see it.
    """
    request = pb.SubscribeEntriesRequest(commitment=pb.PROCESSED)
    request.transactions["addresses"].account_include.extend(addresses)
    return request


class ShredsStream(Subscription[ShredsEvent]):
    """An open subscription. `subscribe_shreds` makes it."""

    def __init__(
        self,
        endpoint: str,
        request: pb.SubscribeEntriesRequest | None = None,
        *,
        x_token: str | None = None,
        idle_timeout: float | None = None,
        max_retries: int | None = None,
        root_certificates: bytes | None = None,
    ) -> None:
        super().__init__()
        self._request = pb.SubscribeEntriesRequest()
        if request is not None:
            self._request.CopyFrom(request)
        self._token = (x_token or "").strip() or None
        self._root_certificates = root_certificates
        self._retries = Retries(max_retries)
        scheme = endpoint.strip().partition("://")[0].lower()
        if scheme == "quic":
            from ._shreds_quic import reader

            self._read = reader(self, endpoint, self._token, request, root_certificates)
        elif scheme not in ("http", "https"):
            raise ValueError(
                "the endpoint must be a URL: quic://host for Shreds QUIC, and http://host:port or "
                "https://host for Shreds gRPC"
            )
        else:
            self._target, self._tls = parse_endpoint(endpoint)
            self._read = self._read_grpc
            idle_timeout = idle_timeout or 30.0
        self._idle_timeout = None if idle_timeout == math.inf else idle_timeout

        self._watchdog = Watchdog(None, lambda: None)
        self._lost = False
        """Transactions are missing, and the application has not heard it yet."""
        self._since: float | None = None
        """When the server took the request of this connection."""
        self._any = False
        """This connection brought a transaction."""
        self._quiet = False
        """This connection ended by the idle timeout."""

    async def _connect_until_refused(self) -> None:
        while True:
            self._since, self._any, self._quiet = None, False, False
            error = await self._receive()
            now = time.monotonic()
            # Over gRPC a server can send its headers and then refuse the request.
            accepted = self._any or (self._since is not None and error.code not in REFUSALS)
            if self._since is not None:
                self._lost = True
            # With a filter that matches rarely, nothing but the time tells that it works.
            stayed = self._quiet or now - (self._since or now) > MAX_DELAY
            progress = self._any or (accepted and stayed)
            delay = self._retries.next(Outcome(error, accepted, accepted), progress, now)
            if delay is None:
                raise error
            self._add(Disconnected((), None, error))
            await asyncio.sleep(delay)

    async def _receive(self) -> StreamError:
        """Reads one connection to its end."""
        try:
            async with asyncio.timeout(None) as silence:
                with Watchdog(self._idle_timeout, lambda: silence.reschedule(0)) as self._watchdog:
                    await self._read()
        except TimeoutError:
            self._quiet = True
            message = f"nothing received for {self._idle_timeout} s"
            return StreamError(grpc.StatusCode.DEADLINE_EXCEEDED, message)
        except StreamError as error:
            return error
        raise AssertionError("a connection ends with an error")

    async def _read_grpc(self) -> None:
        async def requests() -> AsyncIterator[pb.SubscribeEntriesRequest]:
            yield self._request

        connection = Connection(
            METHOD,
            self._target,
            tls=self._tls,
            token=self._token,
            requests=requests(),
            root_certificates=self._root_certificates,
        )
        try:
            if await connection.answered():
                self.started()
            while True:
                batch = pb.Entry.FromString(await connection.read())
                self.alive()
                for entry, index, raw, decoded in decode_entries(batch.entries):
                    accounts = decoded.accounts
                    vote = any(
                        call.program < len(accounts) and accounts[call.program] == VOTE_PROGRAM
                        for call in decoded.instructions
                    )
                    self.add(ShredsTransaction(batch.slot, entry, index, vote, raw, decoded))
        except ValueError as error:
            raise StreamError(grpc.StatusCode.INTERNAL, str(error)) from None
        finally:
            await connection.close()

    # What a connection tells the stream.

    def started(self) -> None:
        """The server took the request, so the stream goes on from here."""
        self._since = time.monotonic()
        self._tell()

    def alive(self) -> None:
        """Something arrived."""
        self._watchdog.quiet = 0

    def add(self, transaction: ShredsTransaction) -> None:
        """Hands a transaction to the application.

        A server of Shreds does not wait for a client. So when there is no room the transaction is
        lost, and the application hears that.
        """
        self._any = True
        if self._tell() and not self._full():
            self._add(transaction, len(transaction.raw))
        else:
            self._lost = True

    def lose(self) -> None:
        """A transaction did not arrive whole."""
        self._lost = True
        self._tell()

    def _tell(self) -> bool:
        """Lets the application know of a loss. False when there is no room even for that."""
        if self._lost and not self._full():
            self._lost = False
            self._add(UpdatesLost(None))
        return not self._lost


def subscribe_shreds(
    endpoint: str,
    request: pb.SubscribeEntriesRequest | None = None,
    *,
    x_token: str | None = None,
    idle_timeout: float | None = None,
    max_retries: int | None = None,
    root_certificates: bytes | None = None,
) -> ShredsStream:
    """Subscribes to the transactions of a Shreds server, and keeps the stream going.

        async with subscribe_shreds("quic://host", shreds_for([address])) as stream:
            async for event in stream:
                ...

    An event is a `ShredsTransaction`, a `Disconnected` or an `UpdatesLost`. The transactions come
    before the block is done, earlier than over Geyser, and have no result and no logs. Shreds have
    no replay: what the server sends between two connections is lost, and `UpdatesLost` says so.
    The stream ends with a `StreamError` when the server refuses the request.

    The server does not wait for you either. Hand long work to another task or thread: while your
    code blocks the event loop, transactions over QUIC can get lost without a word.

    - `endpoint`: quic://host for Shreds QUIC, whose port is 443 when there is none, and
      http://host:port or https://host:port for Shreds gRPC. QUIC needs
      `pip install "solana-stream-sdk[quic]"`.
    - `request`: the filters, from `shreds_for` for example. None leaves them to the server.
    - `x_token`: the token that your provider gave you, if it uses one.
    - `idle_timeout`: connect again when nothing arrived for this many seconds. None is 30 seconds
      over gRPC, and no limit over QUIC, which notices by itself when a connection is dead. If your
      filters match rarely, take a longer time over gRPC, or `math.inf`.
    - `max_retries`: how many times in a row to connect again without getting anywhere, before the
      stream ends with the error. None is no limit.
    - `root_certificates`: the certificates to trust, as PEM, instead of the public ones.
    """
    return ShredsStream(
        endpoint,
        request,
        x_token=x_token,
        idle_timeout=idle_timeout,
        max_retries=max_retries,
        root_certificates=root_certificates,
    )
