"""The cases of bench/cases, which every SDK of this repository has to pass."""

import asyncio
import json

import grpc
import pytest
from conftest import CASES, transactions

from solana_stream_sdk import (
    GeyserError,
    SubscribeUpdate,
    UpdatesLost,
    geyser,
    subscribe_geyser,
)

FILES = sorted(CASES.glob("geyser-*.json"))


def test_there_are_cases():
    assert len(FILES) >= 8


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
    async with (
        asyncio.timeout(60),
        subscribe_geyser(await play(file), request, idle_timeout=1) as stream,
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


async def test_a_wrong_filter_ends_the_stream_at_once(play):
    url = await play(CASES / "geyser-long-list.json")
    async with asyncio.timeout(10), subscribe_geyser(url, transactions()) as stream:
        with pytest.raises(GeyserError) as error:
            await anext(stream)
    assert error.value.code is grpc.StatusCode.INVALID_ARGUMENT
