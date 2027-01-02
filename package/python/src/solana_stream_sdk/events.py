"""What a stream gives you besides updates."""

from dataclasses import dataclass
from typing import NamedTuple

import grpc


class StreamError(Exception):
    """A connection ended or could not be opened. `code` is the gRPC status."""

    def __init__(self, code: grpc.StatusCode, message: str) -> None:
        super().__init__(f"{code.name}: {message}")
        self.code = code
        self.message = message


GeyserError = StreamError
"""Its name when Geyser was the only source."""


class BankRef(NamedTuple):
    """Names a bank: one version of a slot. A slot has more than one when the chain forks.

    `bank_id` is the number that the validator behind the server gave it. Another server can
    give the same number to another bank.
    """

    slot: int
    bank_id: int


@dataclass(frozen=True, slots=True)
class Disconnected:
    """A connection ended or could not be opened, and the stream connects again by itself.

    If you keep a state for each slot, such as sums or lists, drop what you made from
    `partial_banks`: they had not arrived whole. The server sends the banks from
    `replay_from_slot` on again, whole. It is None when the stream goes on at the live slot.
    """

    partial_banks: tuple[BankRef, ...]
    replay_from_slot: int | None
    error: StreamError


@dataclass(frozen=True, slots=True)
class UpdatesLost:
    """Updates may be missing, and nothing sends them again.

    It comes when the stream goes on. For Geyser, that is after a cut that was longer than the
    server keeps slots, which is about a minute. Shreds are never sent again, so it comes after
    every cut, and when the application is too slow for what arrives.

    Load the current state again, over RPC for example. If an update then has an older slot than
    what you loaded, keep what you loaded.

    `replay_from_slot` is where the stream goes on, and None at the live slot.
    """

    replay_from_slot: int | None
