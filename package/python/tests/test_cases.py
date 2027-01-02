"""The cases of bench/cases, which every SDK of this repository has to pass."""

import asyncio
import json

import grpc
import pytest
from conftest import CASES, transactions

from solana_stream_sdk import (
    GeyserError,
    ShredsTransaction,
    SubscribeUpdate,
    UpdatesLost,
    geyser,
    shreds_for,
    subscribe_geyser,
    subscribe_shreds,
)

FILES = sorted(CASES.glob("geyser-*.json"))
SHREDS = sorted(CASES.glob("shreds-*.json"))


def test_there_are_cases():
    assert len(FILES) >= 8 and len(SHREDS) >= 4


@pytest.mark.parametrize("file", FILES, ids=lambda file: file.stem)
async def test_case(file, play):
    case = json.loads(file.read_text())
    addresses = [f"{number:044}" for number in range(case.get("addresses", 1))]
    request = transactions()
    request.accounts["accounts"].CopyFrom(geyser.SubscribeRequestFilterAccounts(account=addresses))
    missing = {
        (slot, index)
        for first, last in case["result"]["slots"]
        for slot in range(first, last + 1)
        for index in range(3)
    }
    missed = False
    address, _ = await play(file)
    async with (
        asyncio.timeout(60),
        subscribe_geyser(f"http://{address}", request, idle_timeout=1) as stream,
    ):
        async for event in stream:
            match event:
                case UpdatesLost():
                    missed = True
                case SubscribeUpdate():
                    assert "__reconn" not in event.filters
                    if event.HasField("transaction"):
                        signature = event.transaction.transaction.signature
                        slot = int.from_bytes(signature[:8], "little")
                        assert slot == event.transaction.slot
                        missing.discard((slot, signature[8]))
            if not missing:
                break
    assert missed == case["result"]["missed"]


@pytest.mark.parametrize("scheme", ["http", "quic"])
@pytest.mark.parametrize("file", SHREDS, ids=lambda file: file.stem)
async def test_shreds_case(file, scheme, play):
    case = json.loads(file.read_text())
    request = shreds_for(f"{number:044}" for number in range(case.get("addresses", 1)))
    missing = {slot for first, last in case["result"]["slots"] for slot in range(first, last + 1)}
    missed = False
    address, certificate = await play(file)
    async with (
        asyncio.timeout(60),
        subscribe_shreds(
            f"{scheme}://{address}", request, idle_timeout=1, root_certificates=certificate
        ) as stream,
    ):
        async for event in stream:
            match event:
                case UpdatesLost():
                    missed = True
                case ShredsTransaction():
                    assert int.from_bytes(event.signature[:8], "little") == event.slot
                    assert event.decode().signatures[0] == event.signature
                    assert not event.vote
                    missing.discard(event.slot)
            if not missing:
                break
    assert missed == case["result"]["missed"]


async def test_a_wrong_filter_ends_the_stream_at_once(play):
    address, _ = await play(CASES / "geyser-long-list.json")
    url = f"http://{address}"
    async with asyncio.timeout(10), subscribe_geyser(url, transactions()) as stream:
        with pytest.raises(GeyserError) as error:
            await anext(stream)
    assert error.value.code is grpc.StatusCode.INVALID_ARGUMENT
