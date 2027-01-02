import struct

import pytest
from conftest import ROOT
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey

from solana_stream_sdk import Transaction, decode_transaction
from solana_stream_sdk._transaction import decode_entries, first_signature


def sample() -> list[bytes]:
    """64 transactions of a mainnet block, 27 of them of version 1."""
    data = (ROOT / "bench/inputs/sample.entries").read_bytes()
    transactions = []
    while data:
        end = 4 + int.from_bytes(data[:4], "little")
        transactions += [raw for _, _, raw, _ in decode_entries(data[4:end])]
        data = data[end:]
    assert len(transactions) == 64
    return transactions


def length(number: int) -> bytes:
    return bytes([number]) if number < 0x80 else bytes([number & 0x7F | 0x80, number >> 7])


def sized(data: bytes) -> bytes:
    return length(len(data)) + data


def encode(tx: Transaction) -> tuple[bytes, bytes]:
    """The message and the transaction again. The decoder is right when they are the same."""
    header = bytes([tx.signer_count, tx.readonly_signers, tx.readonly_others])
    accounts, signatures = b"".join(tx.accounts), b"".join(tx.signatures)
    calls = tx.instructions
    if tx.limits:
        settings = sum(
            bit for bit, limit in zip((3, 4, 8, 16), tx.limits, strict=True) if limit is not None
        )
        limits = [
            struct.pack(form, limit)
            for form, limit in zip(("<Q", "<I", "<I", "<I"), tx.limits, strict=True)
            if limit is not None
        ]
        message = b"".join(
            [
                b"\x81" + header + struct.pack("<I", settings) + tx.blockhash,
                bytes([len(calls), len(tx.accounts)]) + accounts,
                *limits,
                *(struct.pack("<BBH", c.program, len(c.accounts), len(c.data)) for c in calls),
                *(call.accounts + call.data for call in calls),
            ]
        )
        return message, message + signatures
    message = header + length(len(tx.accounts)) + accounts + tx.blockhash + length(len(calls))
    for call in calls:
        message += bytes([call.program]) + sized(call.accounts) + sized(call.data)
    if tx.version == "0":
        message = b"\x80" + message + length(len(tx.lookups))
        for lookup in tx.lookups:
            message += lookup.table + sized(lookup.writable) + sized(lookup.readonly)
    return message, length(len(tx.signatures)) + signatures + message


def test_transactions_of_every_version():
    versions = set()
    for raw in sample():
        transaction = decode_transaction(raw)
        message, again = encode(transaction)
        assert again == raw
        key = Ed25519PublicKey.from_public_bytes(transaction.accounts[0])
        key.verify(first_signature(raw), message)
        versions.add(transaction.version)
    assert versions == {"legacy", "0", "1"}


def test_damaged_transactions_are_errors():
    for raw in sample()[:12]:
        for end in range(len(raw)):
            with pytest.raises(ValueError):
                decode_transaction(raw[:end])
        with pytest.raises(ValueError):
            decode_transaction(raw + b"\0")
    # One entry that says it has a transaction, without one, and then with something else.
    entry = bytes([1, *bytes(47), 1, *bytes(15)])
    for batch in (b"", b"\xff" * 8, entry[:20], entry[:56], entry):
        with pytest.raises(ValueError):
            list(decode_entries(batch))
    # A block marker of Alpenglow: no entries, and then the marker.
    assert list(decode_entries(bytes(8) + b"\1\2\3")) == []
