# Geyser starter for Python

Prints the transactions of a Solana program as they happen, with `asyncio`. Copy this folder and put your own logic in. The connection, the reconnects and the repeated updates are taken care of.

New to Solana? [Geyser basics](../../docs/geyser-basics.md) explains the few words you need.

## Run it

You need Python 3.11 or later, and a Yellowstone (Geyser) gRPC endpoint. [ERPC](https://dashboard.erpc.global/en) has them, and so do other providers.

```bash
git clone https://github.com/ValidatorsDAO/solana-stream.git
cd solana-stream/client/geyser-py

python3 -m venv .venv
source .venv/bin/activate          # Windows: .venv\Scripts\activate
pip install ../../package/python -r requirements.txt

cp .env.example .env               # Then set GEYSER_ENDPOINT in .env.
python main.py
```

```text
2026-12-31 12:00:00,000 slot 485402241: 5h6xBEauJ3PK6SWCZ1PGjBvj8vDdWG3KpwATGy1ARAXFSDwt8GFXM7W5Ncn16wmqokgpiKRLuS83KUxyZyv2sUYv
```

`Ctrl+C` stops it.

`pip install ../../package/python` takes the SDK from this repository. It is not on PyPI yet.

## Make it yours

| File | What you do there |
| --- | --- |
| [`filters.py`](filters.py) | Choose what the server sends: programs, accounts, slots, blocks |
| [`main.py`](main.py) | Put your logic into `on_transaction`, `on_account` and `on_updates_lost` |
| [`seen.py`](seen.py) | Nothing. It leaves out transactions that the server sends again |
| [`settings.py`](settings.py) | Read more settings from `.env` |

- A handler can `await` what it needs. The next update waits until it is done, and none is dropped.
- Do not block the event loop, with `requests` or `time.sleep` for example. Use a library for `asyncio`, or `await asyncio.to_thread(...)`.
- An error in a handler ends the program, so that you see it. Catch the ones that you can live with.
- If you are slower than the updates for long, the server ends the connection. The stream goes on where it was. If the server no longer has those slots, `on_updates_lost` is called.

## Test it without an endpoint

The repository has a server that cuts the connection, repeats updates and forgets slots. This runs your program against it (it needs Rust once, to build the server):

```bash
# From the root of the repository
cargo build -p stream-cases
python bench/cases/starter.py python client/geyser-py/main.py
```

## More

[The Python SDK](../../package/python/README.md) · [All languages](../../docs/languages.md) · [Changelog](../../CHANGELOG.md)
