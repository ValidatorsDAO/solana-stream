# Solana Stream SDK for Python

Real-time Solana data for `asyncio`: transactions, accounts, slots and blocks from a Yellowstone (Geyser) gRPC server, as they happen.

- **It keeps going.** After a cut or a silence it connects again and goes on where it stopped. It tells you when updates may be missing.
- **It drops nothing.** If your code is slower than the updates, the stream waits for it.
- **It is plain Python.** `pip` installs it without a compiler, and all of it is typed.

New to Solana? [Geyser basics](https://github.com/ValidatorsDAO/solana-stream/blob/main/docs/geyser-basics.md) explains the few words you need. To start from a program that runs, take the [starter](https://github.com/ValidatorsDAO/solana-stream/tree/main/client/geyser-py).

## Install

Python 3.11 or later:

```bash
pip install solana-stream-sdk
```

You also need the address of a Geyser gRPC server. [ERPC](https://dashboard.erpc.global/en) has them, and so do other providers.

## Use

```python
import asyncio

from solana_stream_sdk import (
    Disconnected,
    SubscribeRequest,
    SubscribeUpdate,
    UpdatesLost,
    base58,
    geyser,
    subscribe_geyser,
)

USDC = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"

request = SubscribeRequest(
    transactions={
        "usdc": geyser.SubscribeRequestFilterTransactions(
            vote=False, failed=False, account_include=[USDC]
        ),
    },
    commitment=geyser.CONFIRMED,
)


async def main() -> None:
    async with subscribe_geyser("http://your-endpoint:10000", request) as stream:
        async for event in stream:
            match event:
                case SubscribeUpdate(transaction=update) if event.HasField("transaction"):
                    print(update.slot, base58(update.transaction.signature))
                case Disconnected(error=error):
                    print("connecting again:", error)
                case UpdatesLost():
                    print("updates may be missing")


asyncio.run(main())
```

If your provider gave you a token, pass it as `x_token="..."`. An address with `https://` uses TLS.

## Events

| Event | What it says | What to do |
| --- | --- | --- |
| `SubscribeUpdate` | An update that your filters asked for. `event.WhichOneof("update_oneof")` names what is in it: `transaction`, `account`, `slot`, `block`, `block_meta`, `entry` and so on | Your work. The same update can come again after a reconnect, so make that safe: with the signature as a unique key, for example |
| `Disconnected` | The connection ended or could not be opened, and the stream connects again by itself. It has `error`, `partial_banks` and `replay_from_slot` | Often nothing. If you add something up for each slot, drop what you have for the slots in `partial_banks`: they come again as a whole |
| `UpdatesLost` | Updates may be missing, and nothing sends them again. It comes after a cut that was longer than the server keeps slots, about a minute | If you keep a state, load it again, over RPC for example |

The stream ends with a `GeyserError` when the server refuses the request, because of a wrong token or too many addresses for example. Trying the same again would not help. `error.code` is the gRPC status.

## Good to know

- **Change the filters** of an open stream with `stream.set_request(request)`.
- **Wait as long as you need** for an event, with `await`. Up to 64 MiB of updates wait in the program, and after that the server has to wait. If you are slower for long, the server ends the connection. The stream then goes on where it was, or says that updates are lost.
- **Do not block the event loop**, with `requests` or `time.sleep` for example. Nothing else runs in that time, this stream included.
- **`idle_timeout`** (30 seconds) is how long nothing may arrive before the stream connects again. Servers send a ping every 10 seconds, so keep it above 20.
- **`max_retries`** (no limit) ends the stream with the error after so many reconnects in a row that got nowhere. The first one comes after 0.1 seconds, and the waits double up to 30.
- **`channel_options`** go to gRPC, for a proxy for example.
- With `commitment=geyser.FINALIZED`, the stream goes on from the last finalized slot, so that nothing is left out.
- The SDK does not write logs and reads no environment variables.

## Limits

- Geyser gRPC only. Shreds are in the [Rust and TypeScript SDKs](https://github.com/ValidatorsDAO/solana-stream/blob/main/docs/languages.md) for now.
- It uses `grpcio`, and one stream uses one processor core. That is plenty for the transactions of a few programs. For everything that happens on the chain, look at [the measurements](https://github.com/ValidatorsDAO/solana-stream/blob/main/docs/performance.md#python-and-go) first, and consider Go or Rust.
- `grpcio` 1.67.1 or later and `protobuf` 6.31.1 or later, up to 7.

[Changelog](https://github.com/ValidatorsDAO/solana-stream/blob/main/CHANGELOG.md) · [Issues](https://github.com/ValidatorsDAO/solana-stream/issues) · Apache-2.0
