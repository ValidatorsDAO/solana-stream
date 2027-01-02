"""Transactions in the wire format of Solana."""

from collections.abc import Iterator
from typing import NamedTuple

SIGNATURE_BYTES = 64
KEY_BYTES = 32

VERSION_BIT = 0x80
"""Set in the first byte of a message that has a version."""


class Instruction(NamedTuple):
    """Calls a program. `program` and each byte of `accounts` are places in the accounts of the
    transaction.

    In version 0, a place after the last one is an account of the lookup tables: first all writable
    ones, in the order of `lookups`, and then all others.
    """

    program: int
    accounts: bytes
    data: bytes


class AddressLookup(NamedTuple):
    """Takes accounts out of a lookup table, by their places in it."""

    table: bytes
    writable: bytes
    readonly: bytes


class TransactionLimits(NamedTuple):
    """What a version 1 transaction asks for. What it does not say is None."""

    priority_fee: int | None
    """Lamports."""
    compute_units: int | None
    loaded_accounts_data: int | None
    """Bytes."""
    heap: int | None
    """Bytes."""


class Transaction(NamedTuple):
    """A decoded transaction. Every version has the same shape.

    The first `signer_count` accounts sign it. Of these, the last `readonly_signers` cannot change,
    and of the others the last `readonly_others`. An account has 32 bytes, and `base58` gives the
    address.
    """

    signatures: tuple[bytes, ...]
    """The first one names the transaction."""
    version: str
    """"legacy", "0" or "1"."""
    signer_count: int
    readonly_signers: int
    readonly_others: int
    accounts: tuple[bytes, ...]
    blockhash: bytes
    """The recent blockhash, or the durable nonce."""
    instructions: tuple[Instruction, ...]
    lookups: tuple[AddressLookup, ...]
    """Accounts that the transaction takes from tables on the chain. Only version 0 has them."""
    limits: TransactionLimits | None
    """Only version 1 has them."""


def decode_transaction(raw: bytes) -> Transaction:
    """Reads a transaction: legacy, version 0 or version 1. Raises ValueError if it is none."""
    reader = _Reader(raw)
    transaction = reader.transaction()
    reader.end()
    return transaction


def decode_entries(batch: bytes) -> Iterator[tuple[int, int, bytes, Transaction]]:
    """The transactions of a batch of entries, which is what one message of Shreds gRPC carries:
    the entry, the place in the entry, the transaction as it is on the wire, and decoded."""
    reader = _Reader(batch)
    entries = reader.integer(8)
    if not entries:
        # A block marker of Alpenglow looks like this, with the marker after the 0.
        return
    for entry in range(entries):
        reader.take(8 + KEY_BYTES)  # The number of hashes, and the hash.
        for index in range(reader.integer(8)):
            start = reader.position
            transaction = reader.transaction()
            yield entry, index, batch[start : reader.position], transaction
    reader.end()


def first_signature(raw: bytes) -> bytes:
    """Finds the first signature without decoding the rest."""
    if raw[:1] == b"\x81":
        # In version 1 the signatures are at the end.
        start = len(raw) - raw[1] * SIGNATURE_BYTES if len(raw) > 1 else 0
        if 2 <= start < len(raw):
            return raw[start : start + SIGNATURE_BYTES]
    else:
        reader = _Reader(raw)
        if reader.length():
            return reader.take(SIGNATURE_BYTES)
    raise ValueError("not a transaction: it has no signature")


class _Reader:
    def __init__(self, data: bytes) -> None:
        self.data = data
        self.position = 0

    def end(self) -> None:
        if self.position != len(self.data):
            raise ValueError("not a transaction: there is more after its end")

    def take(self, count: int) -> bytes:
        start = self.position
        self.position = end = start + count
        if end > len(self.data):
            raise ValueError("not a transaction: it is cut off")
        return self.data[start:end]

    def integer(self, size: int) -> int:
        return int.from_bytes(self.take(size), "little")

    def length(self) -> int:
        """The length of a list: 7 bits in each byte, in 1 to 3 bytes."""
        length = 0
        for shift in (0, 7, 14):
            byte = self.integer(1)
            length |= (byte & 0x7F) << shift
            if byte < 0x80:
                # Only the shortest way to write a length is valid.
                if length > 0xFFFF or (shift and not byte):
                    break
                return length
        raise ValueError("not a transaction: invalid length")

    def list(self, count: int, size: int) -> tuple[bytes, ...]:
        data = self.take(count * size)
        return tuple(data[start : start + size] for start in range(0, len(data), size))

    def version(self) -> int | None:
        """The version at this place, or None when there is a number without a version."""
        byte = self.data[self.position] if self.position < len(self.data) else 0
        return byte & ~VERSION_BIT if byte & VERSION_BIT else None

    def transaction(self) -> Transaction:
        version = self.version()
        if version == 1:
            return self.version_1()
        if version is not None:
            raise ValueError(f"unknown transaction version {version}")
        signatures = self.list(self.length(), SIGNATURE_BYTES)
        version = self.version()
        if version is not None:
            self.take(1)
            if version != 0:
                raise ValueError(f"unknown transaction message version {version}")
        signers, readonly_signers, readonly_others = self.take(3)
        accounts = self.list(self.length(), KEY_BYTES)
        blockhash = self.take(KEY_BYTES)
        instructions = tuple(
            Instruction(self.integer(1), self.take(self.length()), self.take(self.length()))
            for _ in range(self.length())
        )
        lookups = tuple(
            AddressLookup(self.take(KEY_BYTES), self.take(self.length()), self.take(self.length()))
            for _ in range(0 if version is None else self.length())
        )
        return Transaction(
            signatures,
            "legacy" if version is None else "0",
            signers,
            readonly_signers,
            readonly_others,
            accounts,
            blockhash,
            instructions,
            lookups,
            None,
        )

    def version_1(self) -> Transaction:
        """Here the message comes first, and the signatures come last."""
        self.take(1)
        signers, readonly_signers, readonly_others = self.take(3)
        settings = self.integer(4)
        # The fee has two bits, which are equal.
        if settings >= 1 << 5 or settings & 3 in (1, 2):
            raise ValueError(f"unknown transaction settings {settings:b}")
        blockhash = self.take(KEY_BYTES)
        count = self.integer(1)
        accounts = self.list(self.integer(1), KEY_BYTES)
        limits = TransactionLimits(
            self.integer(8) if settings & 3 else None,
            *(self.integer(4) if settings & bit else None for bit in (4, 8, 16)),
        )
        headers = self.list(count, 4)
        instructions = tuple(
            Instruction(
                header[0], self.take(header[1]), self.take(int.from_bytes(header[2:], "little"))
            )
            for header in headers
        )
        return Transaction(
            self.list(signers, SIGNATURE_BYTES),
            "1",
            signers,
            readonly_signers,
            readonly_others,
            accounts,
            blockhash,
            instructions,
            (),
            limits,
        )
