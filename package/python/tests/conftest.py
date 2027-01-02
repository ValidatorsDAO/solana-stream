import asyncio
import json
import os
from collections.abc import AsyncIterator, Awaitable, Callable
from pathlib import Path

import grpc
import pytest

from solana_stream_sdk import SubscribeRequest, SubscribeUpdate, geyser

ROOT = Path(__file__).parents[3]
CASES = ROOT / "bench" / "cases"

# Plays one subscription, with its number from 0 and its first request.
Script = Callable[[int, SubscribeRequest, grpc.aio.ServicerContext], Awaitable[None]]


@pytest.fixture
async def serve() -> AsyncIterator[Callable[[Script], Awaitable[str]]]:
    """Starts a server that plays a script, and returns its address."""
    servers = []

    async def start(script: Script) -> str:
        numbers = iter(range(1000))

        async def subscribe(_: object, context: grpc.aio.ServicerContext) -> None:
            await script(next(numbers), await context.read(), context)

        handler = grpc.stream_stream_rpc_method_handler(
            subscribe,
            request_deserializer=SubscribeRequest.FromString,
            response_serializer=SubscribeUpdate.SerializeToString,
        )
        server = grpc.aio.server()
        server.add_generic_rpc_handlers(
            (grpc.method_handlers_generic_handler("geyser.Geyser", {"Subscribe": handler}),)
        )
        port = server.add_insecure_port("127.0.0.1:0")
        await server.start()
        servers.append(server)
        return f"127.0.0.1:{port}"

    yield start
    for server in servers:
        await server.stop(None)


@pytest.fixture
async def play() -> AsyncIterator[Callable[[Path], Awaitable[tuple[str, bytes]]]]:
    """Starts the server of bench/cases with a case, and returns its address and the certificate
    that a client over QUIC has to trust.

    It is the program in STREAM_CASES, or the one of `cargo build -p stream-cases`.
    """
    builds = [ROOT / "target" / build / "stream-cases" for build in ("debug", "release")]
    server = os.environ.get("STREAM_CASES") or next((str(b) for b in builds if b.exists()), None)
    if server is None:
        pytest.skip("no case server: cargo build -p stream-cases")
    processes = []

    async def start(case: Path) -> tuple[str, bytes]:
        process = await asyncio.create_subprocess_exec(
            server, str(case), stdout=asyncio.subprocess.PIPE
        )
        processes.append(process)
        assert process.stdout is not None
        first = json.loads(await process.stdout.readline())
        return first["listening"], first["certificate"].encode()

    yield start
    for process in processes:
        process.kill()
        await process.wait()


def transactions(*names: str) -> SubscribeRequest:
    request = SubscribeRequest()
    for name in names or ("all",):
        request.transactions[name].SetInParent()
    return request


def transaction(slot: int) -> SubscribeUpdate:
    update = SubscribeUpdate(filters=["all"])
    update.transaction.slot = update.transaction.bank_id = slot
    return update


def meta(slot: int, *filters: str) -> SubscribeUpdate:
    """What the filter of the stream itself brings at the end of a bank."""
    update = SubscribeUpdate(filters=["__reconn", *filters])
    update.block_meta.slot = update.block_meta.bank_id = slot
    return update


def slot_status(slot: int, status: geyser.SlotStatus) -> SubscribeUpdate:
    update = SubscribeUpdate(filters=["__reconn"])
    update.slot.slot = update.slot.bank_id = slot
    update.slot.status = status
    return update
