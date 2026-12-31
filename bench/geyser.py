"""From a Geyser server to an application: the Python SDK, and grpcio alone.

The SDK asks for slots and block metas too, because they tell it where to go on after a cut. The
server here has three transactions in a slot, so these double what arrives. A slot of the mainnet
has hundreds, and there they are next to nothing. To tell that from the work of the SDK, grpcio
runs twice: with the transactions only, and with everything that the SDK asks for.

    cargo build --release -p stream-cases
    pip install ./package/python
    python bench/geyser.py [updates a second] [rounds]

Without a number of updates, or with 0, the server sends as fast as the client takes them. Each
client runs in a process of its own, one after the other. Go has the same as a benchmark:

    cd package/go && go test -run '^$' -bench Updates
"""

import asyncio
import json
import os
import platform
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).parents[1]
SERVER = os.environ.get("STREAM_CASES", str(ROOT / "target/release/stream-cases"))
WARM_SECONDS, SECONDS = 1, 3
TRANSACTIONS = 3  # A slot of the server has three.
CLIENTS = ("grpcio", "grpcio-same-messages", "sdk")


def main(rate: int = 0, rounds: int = 3) -> None:
    stream = {"live": 1, "until": 50_000_000}
    if rate:
        stream["per_second"] = -(-rate // TRANSACTIONS)
    case = {
        "about": "Transactions at a fixed rate, or as fast as they are taken.",
        "service": "geyser",
        "streams": [stream],
        "result": {"slots": [[1, 1]], "missed": False},
    }
    with tempfile.TemporaryDirectory() as folder:
        file = Path(folder, "case.json")
        file.write_text(json.dumps(case))
        for _ in range(rounds):
            for name in CLIENTS:
                with subprocess.Popen([SERVER, file], stdout=subprocess.PIPE) as server:
                    address = json.loads(server.stdout.readline())["listening"]
                    try:
                        subprocess.run([sys.executable, __file__, name, address], check=True)
                    finally:
                        server.kill()


async def updates(name: str, address: str):
    from solana_stream_sdk import SubscribeUpdate, geyser, subscribe_geyser

    request = geyser.SubscribeRequest(
        transactions={"all": geyser.SubscribeRequestFilterTransactions()}
    )
    if name == "sdk":
        async with subscribe_geyser(f"http://{address}", request) as stream:
            async for event in stream:
                assert isinstance(event, SubscribeUpdate)
                yield event
    else:
        import grpc

        if name != "grpcio":
            hidden = geyser.SubscribeRequestFilterSlots(
                filter_by_commitment=False, interslot_updates=False
            )
            request.slots["hidden"].CopyFrom(hidden)
            request.blocks_meta["hidden"].SetInParent()
        channel = grpc.aio.insecure_channel(
            address, options=[("grpc.http2.lookahead_bytes", 16 << 20)]
        )
        call = channel.stream_stream(
            "/geyser.Geyser/Subscribe",
            request_serializer=geyser.SubscribeRequest.SerializeToString,
            response_deserializer=SubscribeUpdate.FromString,
        )()
        await call.write(request)
        async for update in call:
            if update.HasField("transaction"):
                yield update


async def client(name: str, address: str) -> None:
    count, delay, last, measuring = 0, 0.0, None, False

    async def handle() -> None:
        nonlocal count, delay, last
        async for update in updates(name, address):
            number = update.transaction.slot * TRANSACTIONS + update.transaction.transaction.index
            assert last is None or number == last + 1, f"{number} after {last}"
            last = number
            if measuring:
                count += 1
                sent = update.created_at
                delay += time.time() - sent.seconds - sent.nanos / 1e9

    task = asyncio.create_task(handle())
    await asyncio.sleep(WARM_SECONDS)
    start, cpu, measuring = time.perf_counter(), time.process_time(), True
    await asyncio.sleep(SECONDS)
    seconds, cpu = time.perf_counter() - start, time.process_time() - cpu
    if task.done():
        task.result()
    result = {
        "client": name,
        "updatesPerSecond": round(count / seconds),
        "cpuMicrosPerUpdate": round(cpu / count * 1e6, 1),
        "meanDelayMs": round(delay / count * 1e3, 2),
        "load": round(os.getloadavg()[0], 1),
        "python": platform.python_version(),
    }
    print(json.dumps(result), flush=True)
    os._exit(0)


if __name__ == "__main__":
    if sys.argv[1:] and sys.argv[1] in CLIENTS:
        asyncio.run(client(*sys.argv[1:]))
    else:
        main(*map(int, sys.argv[1:]))
