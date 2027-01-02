import asyncio
import datetime
import ipaddress
import struct
import subprocess
import sys

import grpc
import pytest
from aioquic.asyncio import QuicConnectionProtocol, serve
from aioquic.quic import events
from aioquic.quic.configuration import QuicConfiguration
from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec

from solana_stream_sdk import (
    Disconnected,
    ShredsTransaction,
    StreamError,
    UpdatesLost,
    _shreds_quic,
    _subscription,
    shreds_for,
    subscribe_shreds,
)

FRAME = struct.Struct("<BBQIHH")


def frame(slot: int, raw: bytes = b"\0") -> bytes:
    return FRAME.pack(1, 0, slot, 2, 3, len(raw)) + raw


def answer(code: int = 0, message: bytes = b"") -> bytes:
    return b"SQA1" + bytes([code, 0, 0, 0]) + struct.pack("<H", len(message)) + message


@pytest.fixture
def identity(tmp_path):
    """A server key, and the certificate that the client has to trust."""
    key = ec.generate_private_key(ec.SECP256R1())
    issuer, subject = (
        x509.Name([x509.NameAttribute(x509.NameOID.COMMON_NAME, name)])
        for name in ("authority", "server")
    )
    now = datetime.datetime.now(datetime.UTC)
    day = datetime.timedelta(days=1)
    authority_key = ec.generate_private_key(ec.SECP256R1())

    def certificate(name, public, *extensions):
        builder = x509.CertificateBuilder(issuer, name, public, x509.random_serial_number())
        builder = builder.not_valid_before(now - day).not_valid_after(now + day)
        for extension, critical in extensions:
            builder = builder.add_extension(extension, critical)
        return builder.sign(authority_key, hashes.SHA256())

    signs = x509.KeyUsage(False, False, False, False, False, True, False, False, False)
    authority = certificate(
        issuer,
        authority_key.public_key(),
        (x509.BasicConstraints(ca=True, path_length=0), True),
        (signs, True),
        (x509.SubjectKeyIdentifier.from_public_key(authority_key.public_key()), False),
    )
    server = certificate(
        subject,
        key.public_key(),
        (x509.SubjectAlternativeName([x509.IPAddress(ipaddress.ip_address("127.0.0.1"))]), False),
        (
            x509.AuthorityKeyIdentifier.from_issuer_public_key(authority_key.public_key()),
            False,
        ),
    )
    return key, server, authority.public_bytes(serialization.Encoding.PEM)


@pytest.fixture
async def shreds(identity):
    """Starts a QUIC server, for what the one of the cases does not do. It calls a script with each
    connection, its number from 0 and what the client asked for."""
    key, certificate, trusted = identity
    servers = []

    async def start(script):
        numbers = iter(range(1000))

        class Server(QuicConnectionProtocol):
            asked = b""

            def quic_event_received(self, event):
                if isinstance(event, events.StreamDataReceived):
                    self.asked += event.data
                    if event.end_stream:
                        self.task = asyncio.create_task(
                            script(next(numbers), self.asked, self._quic, self.transmit)
                        )

        configuration = QuicConfiguration(
            is_client=False,
            alpn_protocols=["erpc-shreds-quic-v1"],
            certificate=certificate,
            private_key=key,
            max_datagram_frame_size=65535,
        )
        server = await serve("127.0.0.1", 0, configuration=configuration, create_protocol=Server)
        servers.append(server)
        port = server._transport.get_extra_info("sockname")[1]
        return f"quic://127.0.0.1:{port}", trusted

    yield start
    for server in servers:
        server.close()


async def test_shreds_say_when_transactions_are_missing(shreds):
    async def script(number, _, quic, transmit):
        quic.send_stream_data(0, answer(), end_stream=True)
        if number:
            quic.send_datagram_frame(frame(4))
            return transmit()
        # A large transaction that stops in the middle.
        stream = quic.get_next_available_stream_id(is_unidirectional=True)
        quic.send_stream_data(stream, frame(1, bytes(2000))[:1000])
        transmit()
        await asyncio.sleep(0.05)
        quic.reset_stream(stream, 1)
        transmit()
        await asyncio.sleep(0.05)
        quic.send_datagram_frame(frame(2))
        quic.send_datagram_frame(frame(3) + b"\0")
        transmit()

    url, trusted = await shreds(script)
    async with asyncio.timeout(10), subscribe_shreds(url, root_certificates=trusted) as stream:
        seen = [await anext(stream) for _ in range(5)]
    lost = UpdatesLost(None)
    assert seen[:2] == [lost, ShredsTransaction(2, 2, 3, False, b"\0")]
    # After the frame that is none, the next connection goes on, and what came between is missing.
    assert isinstance(seen[2], Disconnected)
    assert seen[2].error.code is grpc.StatusCode.INTERNAL
    assert seen[3:] == [lost, ShredsTransaction(4, 2, 3, False, b"\0")]


async def test_a_server_may_send_hundreds_of_large_transactions_at_once(shreds):
    """A server drops what the client does not let it send, and nothing tells the client."""
    waiting = []

    async def script(_, __, quic, transmit):
        quic.send_stream_data(0, answer(), end_stream=True)
        for slot in range(1000):
            stream = quic.get_next_available_stream_id(is_unidirectional=True)
            quic.send_stream_data(stream, frame(slot, bytes(2000)), end_stream=True)
            waiting.append(quic._streams[stream].is_blocked)
        transmit()

    url, trusted = await shreds(script)
    async with asyncio.timeout(10), subscribe_shreds(url, root_certificates=trusted) as stream:
        slots = {(await anext(stream)).slot for _ in range(1000)}
    assert slots == set(range(1000)) and not any(waiting)


async def test_a_slow_application_hears_that_shreds_are_missing(monkeypatch):
    monkeypatch.setattr(_subscription, "BUFFER_BYTES", 2)
    stream = subscribe_shreds("http://host")
    for slot in range(4):
        stream.add(ShredsTransaction(slot, 0, 0, False, b"\0"))
    assert [event.slot for event, _ in stream._events] == [0, 1]
    stream._events.clear()
    stream._bytes = 0
    stream.add(ShredsTransaction(4, 0, 0, False, b"\0"))
    lost, last = (event for event, _ in stream._events)
    assert lost == UpdatesLost(None) and last.slot == 4


async def test_a_refusal_of_shreds_ends_the_stream(shreds):
    """The server gets the token, and its words reach the application."""

    async def script(_, asked, quic, transmit):
        length = struct.unpack_from("<H", asked, 8)[0]
        quic.send_stream_data(0, answer(7, b"no contract for " + asked[14:][:length]), True)
        transmit()

    url, trusted = await shreds(script)
    async with asyncio.timeout(10):
        async with subscribe_shreds(url, x_token=" me\n", root_certificates=trusted) as stream:
            with pytest.raises(StreamError) as error:
                await anext(stream)
    assert error.value.code is grpc.StatusCode.PERMISSION_DENIED
    assert error.value.message == "no contract for me"


@pytest.fixture
async def shreds_grpc():
    """Starts a gRPC server that does this with each subscription, and returns its address."""
    servers = []

    async def start(script):
        numbers = iter(range(1000))

        async def subscribe(_, context):
            await script(next(numbers), context)

        handler = grpc.unary_stream_rpc_method_handler(subscribe)
        server = grpc.aio.server()
        methods = {"SubscribeEntries": handler}
        name = "shredstream.ShredstreamProxy"
        server.add_generic_rpc_handlers((grpc.method_handlers_generic_handler(name, methods),))
        port = server.add_insecure_port("127.0.0.1:0")
        await server.start()
        servers.append(server)
        return f"http://127.0.0.1:{port}"

    yield start
    for server in servers:
        await server.stop(None)


async def test_a_refusal_over_grpc_is_no_stream(shreds_grpc):
    """Nothing is missing when there was no stream before, and a refusal ends it at once."""

    async def script(number, context):
        if number == 0:
            await context.abort(grpc.StatusCode.UNAVAILABLE, "starting up")
        await context.send_initial_metadata(())
        await context.abort(grpc.StatusCode.PERMISSION_DENIED, "no contract")

    url = await shreds_grpc(script)
    async with asyncio.timeout(10), subscribe_shreds(url) as stream:
        first = await anext(stream)
        assert isinstance(first, Disconnected) and first.error.message == "starting up"
        with pytest.raises(StreamError, match="no contract"):
            await anext(stream)


async def test_quiet_shreds_are_no_failure(shreds_grpc):
    """With a filter that matches rarely, a healthy connection ends by the idle timeout again and
    again. That does not use up `max_retries`."""

    async def script(_, context):
        await context.send_initial_metadata(())
        await asyncio.sleep(60)

    url = await shreds_grpc(script)
    async with (
        asyncio.timeout(10),
        subscribe_shreds(url, idle_timeout=0.1, max_retries=1) as stream,
    ):
        for _ in range(4):
            cut = await anext(stream)
            assert cut.error.code is grpc.StatusCode.DEADLINE_EXCEEDED
            assert await anext(stream) == UpdatesLost(None)


async def test_close_closes_the_socket_of_a_connection_that_is_ending(shreds, monkeypatch):
    async def script(_, __, quic, transmit):
        quic.send_stream_data(0, answer(), end_stream=True)
        quic.send_datagram_frame(b"no frame")
        transmit()

    made, ending = [], asyncio.Event()
    connection_made = _shreds_quic.Client.connection_made

    def remember(self, transport):
        made.append(transport)
        connection_made(self, transport)

    async def wait_closed(_):
        ending.set()
        await asyncio.sleep(60)

    monkeypatch.setattr(_shreds_quic.Client, "connection_made", remember)
    monkeypatch.setattr(_shreds_quic.Client, "wait_closed", wait_closed)
    url, trusted = await shreds(script)
    async with asyncio.timeout(10), subscribe_shreds(url, root_certificates=trusted):
        await ending.wait()
    assert [transport.is_closing() for transport in made] == [True]


async def test_an_unknown_certificate_is_not_trusted(shreds):
    async def script(*_):
        raise AssertionError("the client sent its token")

    url, _ = await shreds(script)
    async with asyncio.timeout(10), subscribe_shreds(url, max_retries=1) as stream:
        cut = await anext(stream)
    assert cut.error.code is grpc.StatusCode.UNAVAILABLE and cut.error.message


@pytest.mark.parametrize(
    "endpoint, options",
    [
        ("quic://", {}),
        ("quic://host:port", {}),
        ("quic://secret..host", {}),
        ("quic://host/secret", {}),
        ("quic://host", {"x_token": "a" * 513}),
        ("quic://host", {"request": shreds_for(["a" * 44] * 2000)}),
    ],
)
def test_a_wrong_shreds_config_is_an_error_at_once(endpoint, options):
    with pytest.raises(ValueError) as error:
        subscribe_shreds(endpoint, **options)
    assert "secret" not in str(error.value)


def test_an_international_host_name_is_the_one_that_dns_knows():
    assert _shreds_quic.parse_endpoint("quic://münchen.example") == ("xn--mnchen-3ya.example", 443)


def test_an_endpoint_without_a_scheme_is_told_the_schemes():
    # A provider may write the address of Shreds QUIC like this.
    with pytest.raises(ValueError, match="quic://host for Shreds QUIC"):
        subscribe_shreds("shreds.example.com:443")


def test_without_the_extra_the_error_says_what_to_install():
    program = """
import sys
sys.modules["aioquic"] = None
import solana_stream_sdk as sdk
sdk.subscribe_shreds("http://host")
sdk.subscribe_shreds("quic://host")
"""
    done = subprocess.run([sys.executable, "-c", program], capture_output=True, text=True)
    assert 'pip install "solana-stream-sdk[quic]"' in done.stderr.splitlines()[-1]
