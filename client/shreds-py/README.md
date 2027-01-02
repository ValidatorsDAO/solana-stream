# Shreds starter for Python

Prints the transactions of a Solana program as the leader sends them out, before they have a result, with `asyncio`. Copy this folder and put your own logic in. The connection and the reconnects are taken care of.

New to Solana? Start with the [Geyser starter](../geyser-py/README.md). Geyser says what a transaction did. Shreds are earlier, and some of their transactions fail.

## Run it

You need Python 3.11 or later, and a Shreds endpoint. [ERPC](https://dashboard.erpc.global/en) has them.

```bash
git clone https://github.com/ValidatorsDAO/solana-stream.git
cd solana-stream/client/shreds-py

python3 -m venv .venv
source .venv/bin/activate          # Windows: .venv\Scripts\activate
pip install -r requirements.txt

cp .env.example .env               # Then set SHREDS_ENDPOINT in .env.
python main.py
```

```text
2026-12-31 12:00:00,000 slot 485402241: 5h6xBEauJ3PK6SWCZ1PGjBvj8vDdWG3KpwATGy1ARAXFSDwt8GFXM7W5Ncn16wmqokgpiKRLuS83KUxyZyv2sUYv, 5 instructions
```

`Ctrl+C` stops it.

The endpoint says which way the transactions come:

| `SHREDS_ENDPOINT` | Stream | When a packet is lost |
| --- | --- | --- |
| `quic://host` | Shreds QUIC | The others go on. The transaction in it may not come, and nobody can tell you |
| `http://host`, `https://host` | Shreds gRPC | It is sent again, and all that follow wait for it |

## Make it yours

| File | What you do there |
| --- | --- |
| [`filters.py`](filters.py) | Choose the addresses |
| [`main.py`](main.py) | Put your logic into `on_transaction` and `on_transactions_lost` |
| [`settings.py`](settings.py) | Read more settings from `.env` |

- **Be quick in a handler.** The server does not wait for you. Up to 64 MiB wait in the program. After that some are left out, and `on_transactions_lost` is called. Hand slow work to tasks through an `asyncio.Queue` with a limit.
- **Do not block the event loop**, with `requests` or `time.sleep` for example. Over QUIC, transactions get lost then, and nobody can tell you. Use a library for `asyncio`, or `await asyncio.to_thread(...)`.
- **Nothing is sent again.** After a cut, the stream goes on with what is new, and `on_transactions_lost` is called.
- **Do not act twice** on the same transaction: keep its signature if that would be a problem.
- An error in a handler ends the program, so that you see it. Catch the ones that you can live with.
- On Linux, give the socket room for bursts when you use QUIC: `sudo sysctl -w net.core.rmem_max=8388608`.

## Test it without an endpoint

The repository has a server that cuts the connection, falls silent and refuses. This runs your program against it over gRPC (it needs Rust once, to build the server):

```bash
# From the root of the repository
cargo build -p stream-cases
python bench/cases/starter.py --shreds python client/shreds-py/main.py
```

## More

[The Python SDK](../../package/python/README.md#shreds) · [All languages](../../docs/languages.md) · [Changelog](../../CHANGELOG.md)
