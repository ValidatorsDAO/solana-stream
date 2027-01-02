import pytest
from grpc import StatusCode

from solana_stream_sdk import GeyserError, base58
from solana_stream_sdk._failure import Outcome, Retries, refused_position


@pytest.mark.parametrize(
    ("code", "message", "refused"),
    [
        (
            "OUT_OF_RANGE",
            "broadcast from 100 is not available, last available: 250",
            (True, 250),
        ),
        ("INTERNAL", "from_slot is not supported", (True, None)),
        ("INVALID_ARGUMENT", "first available slot: 250", (True, 250)),
        ("INVALID_ARGUMENT", "failed to get replay position for slot 100", (True, None)),
        (
            "INVALID_ARGUMENT",
            "replay `from_slot` available only for `processed` commitment",
            (True, None),
        ),
        ("INVALID_ARGUMENT", "blocks are not possible to replay", (True, None)),
        (
            "OUT_OF_RANGE",
            "ERPC [ERPC_GRPC_REQUEST_FAILED]: The requested range cannot be served.",
            (True, None),
        ),
        ("DATA_LOSS", "", (True, None)),
        ("DATA_LOSS", "lagged", (False, None)),
        ("OUT_OF_RANGE", "lagged", (False, None)),
        ("INTERNAL", "lagged to send an update", (False, None)),
    ],
)
def test_the_words_of_each_server_for_a_slot_it_cannot_start_at(code, message, refused):
    assert refused_position(Outcome(GeyserError(StatusCode[code], message))) == refused


def test_out_of_range_after_an_update_is_about_something_else():
    assert refused_position(ended(StatusCode.OUT_OF_RANGE, accepted=True)) == (False, None)


def ended(code: StatusCode, **how: bool) -> Outcome:
    return Outcome(GeyserError(code, ""), **how)


def test_a_refused_request():
    refused = ended(StatusCode.RESOURCE_EXHAUSTED)
    dropped = ended(StatusCode.UNAVAILABLE)
    assert Retries().next(refused, False, 0) is None  # The server never took it.

    retries = Retries()
    assert retries.next(ended(StatusCode.UNAVAILABLE, accepted=True), True, 0)
    # The server can count the old connection for a while.
    for now in (1, 60, 119):
        assert retries.next(refused, False, now)
    assert retries.next(refused, False, 121) is None
    # The two minutes start with the first refusal in a row.
    assert retries.next(dropped, False, 130)
    assert retries.next(refused, False, 200)
    assert retries.next(ended(StatusCode.RESOURCE_EXHAUSTED, changed=True), False, 201) is None
    assert Retries().next(ended(StatusCode.OUT_OF_RANGE, moved=True), False, 0)


def test_the_delay_grows_until_a_bank_is_whole():
    retries = Retries(12)
    dropped = ended(StatusCode.UNAVAILABLE)
    delays = [retries.next(dropped, False, 0) for _ in range(13)]
    seconds = [0.1, 0.2, 0.4, 0.8, 1.6, 3.2, 6.4, 12.8, 25.6, 30, 30, 30]
    assert delays == [*map(pytest.approx, seconds), None]
    assert retries.next(dropped, True, 0) == 0.1


def test_the_oldest_slot_of_the_server_does_not_wait():
    retries = Retries()
    for _ in range(12):
        retries.next(ended(StatusCode.UNAVAILABLE), False, 0)
    assert retries.next(ended(StatusCode.OUT_OF_RANGE, moved=True), False, 0) == 0.1


def test_base58():
    assert base58(b"") == ""
    assert base58(bytes(32)) == "1" * 32
    assert base58(b"Hello World!") == "2NEpo7TZRRrLZSi2U"
    assert base58(bytes.fromhex("0000287fb4cd")) == "11233QC4"


def test_base58_of_every_size():
    alphabet = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
    for size in range(1, 65):
        for zeros in range(size):
            data = bytes(zeros) + bytes((255 - 7 * i * size) % 256 for i in range(size - zeros))
            text = base58(data)
            number = 0
            for digit in text:
                number = number * 58 + alphabet.index(digit)
            assert number == int.from_bytes(data, "big")
            assert len(text) - len(text.lstrip("1")) == zeros
