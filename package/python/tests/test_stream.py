import asyncio
import subprocess
import time

import grpc
import pytest
from conftest import transaction, transactions

from solana_stream_sdk import (
    Disconnected,
    GeyserError,
    SubscribeRequest,
    SubscribeUpdate,
    UpdatesLost,
    _shreds_quic,
    _subscription,
    subscribe_geyser,
)
from solana_stream_sdk._connection import parse_endpoint


async def forever() -> None:
    await asyncio.Event().wait()


async def test_the_server_gets_the_token_and_answers_to_its_pings(serve):
    async def script(_, first, context):
        assert dict(context.invocation_metadata())["x-token"] == "secret"
        ping = SubscribeUpdate()
        ping.ping.SetInParent()
        await context.write(ping)
        assert (await context.read()).HasField("ping")
        await context.write(transaction(1))
        await forever()

    url = f"http://{await serve(script)}"
    async with asyncio.timeout(10):
        async with subscribe_geyser(url, transactions(), x_token=" secret\n") as stream:
            assert isinstance(await anext(stream), SubscribeUpdate)


async def test_a_new_request_reaches_the_open_connection_and_the_next_one(serve):
    seen = []

    async def script(number, first, context):
        seen.append(first)
        await context.write(transaction(7))
        if number:
            await forever()
        seen.append(await context.read())
        await context.abort(grpc.StatusCode.UNAVAILABLE, "cut")

    changed = transactions("all", "more")
    async with asyncio.timeout(10):
        async with subscribe_geyser(f"http://{await serve(script)}", transactions()) as stream:
            await anext(stream)
            stream.set_request(changed)
            cut = await anext(stream)
            assert cut.partial_banks == ((7, 7),) and cut.replay_from_slot == 7
            assert (cut.error.code, cut.error.message) == (grpc.StatusCode.UNAVAILABLE, "cut")
            await anext(stream)
    assert [(len(r.transactions), r.from_slot) for r in seen] == [(1, 0), (2, 0), (2, 7)]
    assert all("__reconn" in r.slots and "__reconn" in r.blocks_meta for r in seen)
    assert not changed.slots  # The request of the application stays as it is.


async def test_a_refused_position_without_the_oldest_slot(serve):
    """ERPC does not pass on what the server behind it says."""
    starts = []

    async def script(number, first, context):
        starts.append(first.from_slot if first.HasField("from_slot") else None)
        if number == 1:
            await context.abort(
                grpc.StatusCode.OUT_OF_RANGE,
                "ERPC [ERPC_GRPC_REQUEST_FAILED]: The requested range cannot be served.",
            )
        await context.write(transaction(900 if number else 100))
        if number:
            await forever()

    async with asyncio.timeout(10):
        async with subscribe_geyser(f"http://{await serve(script)}", transactions()) as stream:
            events = [await anext(stream) for _ in range(5)]
    assert [getattr(e, "replay_from_slot", "update") for e in events] == [
        *("update", 100, None, None, "update")
    ]
    assert isinstance(events[3], UpdatesLost)
    assert starts == [None, 100, None]


async def test_a_dead_connection_is_not_used_again(serve):
    """A connection can die without a word, when a router forgets it for example."""

    async def script(number, first, context):
        await context.write(transaction(number + 1))
        await forever()

    host, port = (await serve(script)).split(":")
    writers = []

    async def copy(reader, writer, until=None):
        try:
            async with asyncio.timeout(until):
                while data := await reader.read(65536):
                    writer.write(data)
        except TimeoutError:
            await forever()

    async def proxy(reader, writer):
        up_reader, up_writer = await asyncio.open_connection(host, port)
        writers.extend((up_writer, writer))
        # The first connection lets the request through, and nothing after half a second.
        until = 0.5 if len(writers) == 2 else None
        await asyncio.gather(copy(reader, up_writer, until), copy(up_reader, writer))

    server = await asyncio.start_server(proxy, "127.0.0.1", 0)
    url = f"http://127.0.0.1:{server.sockets[0].getsockname()[1]}"
    async with asyncio.timeout(10):
        async with subscribe_geyser(url, transactions(), idle_timeout=0.7) as stream:
            assert isinstance(await anext(stream), SubscribeUpdate)
            cut = await anext(stream)
            assert cut.error.code is grpc.StatusCode.DEADLINE_EXCEEDED
            assert isinstance(await anext(stream), SubscribeUpdate)
    assert len(writers) == 4
    server.close()
    for writer in writers:
        writer.close()
    await asyncio.gather(*(writer.wait_closed() for writer in writers), return_exceptions=True)


@pytest.mark.parametrize("blocks_the_event_loop", [False, True])
async def test_a_slow_application_gets_every_update(serve, monkeypatch, blocks_the_event_loop):
    monkeypatch.setattr(_subscription, "BUFFER_BYTES", 100)
    rested = asyncio.Event()

    async def script(_, first, context):
        for slot in range(1, 501):
            if slot == 500:
                await rested.wait()
            await context.write(transaction(slot))
        await forever()

    async with asyncio.timeout(20):
        url = f"http://{await serve(script)}"
        async with subscribe_geyser(url, transactions(), idle_timeout=0.5) as stream:
            assert (await anext(stream)).transaction.slot == 1
            # Longer than the silence that ends a connection.
            if blocks_the_event_loop:
                time.sleep(1)  # noqa: ASYNC251
            else:
                await asyncio.sleep(1)
            rested.set()
            assert [(await anext(stream)).transaction.slot for _ in range(499)] == [*range(2, 501)]


async def test_the_error_comes_after_everything_that_arrived_and_stays(serve):
    async def script(_, first, context):
        await context.write(transaction(1))
        await context.abort(grpc.StatusCode.UNAVAILABLE, "cut")

    url = f"http://{await serve(script)}"
    async with asyncio.timeout(10), subscribe_geyser(url, transactions(), max_retries=1) as stream:
        await asyncio.sleep(0.5)
        kinds = [type(await anext(stream)) for _ in range(3)]
        assert kinds == [SubscribeUpdate, Disconnected, SubscribeUpdate]
        for _ in range(2):
            with pytest.raises(GeyserError, match="UNAVAILABLE: cut"):
                await anext(stream)


async def test_close_ends_the_loop_and_leaves_no_task(serve):
    async def script(_, first, context):
        await forever()

    before = asyncio.all_tasks()
    async with asyncio.timeout(10):
        stream = subscribe_geyser(f"http://{await serve(script)}", transactions())
        async with stream:
            asyncio.get_running_loop().call_later(0.2, asyncio.ensure_future, stream.close())
            assert [event async for event in stream] == []
    names = {task.get_name() for task in asyncio.all_tasks() - before}
    assert "solana-stream-sdk geyser" not in names


async def test_the_stream_has_to_be_opened_once():
    stream = subscribe_geyser("http://127.0.0.1:1", transactions())
    with pytest.raises(RuntimeError, match="async with"):
        await anext(stream)
    async with stream:
        assert isinstance(await anext(stream), Disconnected)
    with pytest.raises(RuntimeError, match="again"):
        await stream.__aenter__()


@pytest.mark.parametrize(
    "request_", [SubscribeRequest(), SubscribeRequest(from_slot=5), transactions("__reconn")]
)
def test_requests_that_cannot_work(request_):
    with pytest.raises(ValueError):
        subscribe_geyser("http://localhost", request_)


def test_endpoints():
    assert parse_endpoint("http://127.0.0.1:10000") == ("127.0.0.1:10000", False)
    assert parse_endpoint(" http://example.com/ ") == ("example.com:80", False)
    assert parse_endpoint("https://example.com") == ("example.com:443", True)
    assert parse_endpoint("https://[::1]:2") == ("[::1]:2", True)
    assert _shreds_quic.parse_endpoint("quic://münchen.de") == ("xn--mnchen-3ya.de", 443)
    for wrong in (
        "",
        "example.com:443",
        "grpc://example.com",
        "http://example.com:port",
        "https://example.com/secret",
        "https://example.com?api-key=secret",
        "https://secret:b@example.com",
    ):
        with pytest.raises(ValueError) as error:
            parse_endpoint(wrong)
        assert "secret" not in str(error.value)


async def test_tls(tmp_path, monkeypatch):
    key, certificate = tmp_path / "key.pem", tmp_path / "certificate.pem"
    subprocess.run(  # noqa: ASYNC221
        ["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1"]
        + ["-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost"]
        + ["-keyout", key, "-out", certificate],
        check=True,
        capture_output=True,
    )

    async def subscribe(_, context):
        await context.write(transaction(1))
        await forever()

    handler = grpc.stream_stream_rpc_method_handler(
        subscribe, response_serializer=SubscribeUpdate.SerializeToString
    )
    secure = grpc.aio.server()
    secure.add_generic_rpc_handlers(
        (grpc.method_handlers_generic_handler("geyser.Geyser", {"Subscribe": handler}),)
    )
    pair = (key.read_bytes(), certificate.read_bytes())
    port = secure.add_secure_port("localhost:0", grpc.ssl_server_credentials([pair]))
    await secure.start()
    url = f"https://localhost:{port}"
    trusted = grpc.ssl_channel_credentials(certificate.read_bytes())
    async with asyncio.timeout(10):
        # The certificate is not from a public authority, so this one must not connect.
        async with subscribe_geyser(url, transactions()) as stream:
            assert isinstance(await anext(stream), Disconnected)
        monkeypatch.setattr(grpc, "ssl_channel_credentials", lambda _: trusted)
        async with subscribe_geyser(url, transactions()) as stream:
            assert isinstance(await anext(stream), SubscribeUpdate)
    await secure.stop(None)
