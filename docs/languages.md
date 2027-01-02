# Languages

The same streams, in the language you already use. You do not have to learn Rust to work with Solana data.

| | Geyser gRPC | Shreds gRPC | Shreds QUIC | UDP Shreds | Install |
| --- | :---: | :---: | :---: | :---: | --- |
| [Python](#python) | ✓ | ✓ | ✓ | | `pip install "solana-stream-sdk[quic]"` |
| [Go](#go) | ✓ | ✓ | ✓ | | `go get github.com/ValidatorsDAO/solana-stream/package/go` |
| [TypeScript](#typescript) | ✓ | ✓ | ✓ | | `pnpm add @validators-dao/solana-stream-sdk` |
| [Rust](#rust) | ✓ | ✓ | ✓ | ✓ | `cargo add solana-stream-sdk` |

New to Solana? Read [Geyser basics](geyser-basics.md) first, and start with Geyser gRPC. It has everything that a transaction did, already decoded. Shreds are earlier and rawer.

Each Geyser starter connects again after a cut, goes on where the stream stopped, and says when updates may be missing. In Python and Go, the SDK itself does that, and your program only reads events. Shreds work the same way there, but a server cannot send lost ones again. Both are tested against the [stream cases](../bench/cases/README.md) of this repository, the same files as Rust and TypeScript.

## Python

For services, data pipelines, notebooks and bots with `asyncio`. Everything is typed, and `pip` installs it without a compiler. Without Shreds QUIC, `pip install solana-stream-sdk` is enough.

```python
import asyncio

from solana_stream_sdk import SubscribeRequest, SubscribeUpdate, base58, geyser, subscribe_geyser


async def main() -> None:
    usdc = geyser.SubscribeRequestFilterTransactions(
        vote=False,
        failed=False,
        account_include=["EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"],
    )
    request = SubscribeRequest(transactions={"usdc": usdc}, commitment=geyser.CONFIRMED)

    async with subscribe_geyser("http://your-endpoint:10000", request) as stream:
        async for event in stream:
            if isinstance(event, SubscribeUpdate) and event.HasField("transaction"):
                print(event.transaction.slot, base58(event.transaction.transaction.signature))


asyncio.run(main())
```

Shreds are as short: `subscribe_shreds("quic://your-endpoint", shreds_for([address]))`.

[Geyser starter](../client/geyser-py/README.md) · [Shreds starter](../client/shreds-py/README.md) · [SDK](../package/python/README.md)

## Go

For backend services and workers. It is plain Go without cgo, so it cross-compiles into one binary. One goroutine receives, and a context ends it.

```go
package main

import (
	"context"
	"fmt"
	"log"

	solanastream "github.com/ValidatorsDAO/solana-stream/package/go"
	"github.com/ValidatorsDAO/solana-stream/package/go/geyser"
)

func main() {
	no := false
	stream, err := solanastream.SubscribeGeyser(
		context.Background(),
		solanastream.GeyserConfig{Endpoint: "http://your-endpoint:10000"},
		&geyser.SubscribeRequest{
			Transactions: map[string]*geyser.SubscribeRequestFilterTransactions{"usdc": {
				Vote:           &no,
				Failed:         &no,
				AccountInclude: []string{"EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"},
			}},
			Commitment: geyser.CommitmentLevel_CONFIRMED.Enum(),
		})
	if err != nil {
		log.Fatal(err)
	}
	defer stream.Close()

	for {
		event, err := stream.Recv()
		if err != nil {
			log.Fatal(err)
		}
		if transaction := event.Update.GetTransaction(); transaction != nil {
			fmt.Println(transaction.Slot, solanastream.Base58(transaction.Transaction.Signature))
		}
	}
}
```

Shreds are as short: `SubscribeShreds(ctx, ShredsConfig{Endpoint: "quic://your-endpoint"}, ShredsFor(address))`.

[Geyser starter](../client/geyser-go/README.md) · [Shreds starter](../client/shreds-go/README.md) · [SDK](../package/go/README.md)

## TypeScript

For Node.js services and bots. Geyser and Shreds, with a native core in Rust that npm installs ready to run on Linux and macOS. On Linux ARM64 there are the Shreds only.

[Geyser starter](../client/geyser-ts/README.md) · [Shreds starter](../client/shreds-ts/README.md) · [SDK](../package/solana-stream-sdk/README.md)

## Rust

For the lowest delay and the most control. Rust has every stream, and it is the only one with UDP Shreds: packets straight from the network, which your program puts together itself.

[Geyser starter](../client/geyser-rs/README.md) · [Shreds starter](../client/shreds-rs/README.md) · [UDP receiver](../client/shreds-udp-rs/README.md) · [SDK](../crate/solana-stream-sdk/README.md)

## Which one is fast enough?

Any of them, if your filters choose what you need. The network between you and the server usually takes longer than the SDK. If you take everything that happens on the chain, look at [the measurements](performance.md#python-and-go) first: a Python stream does all its work on one processor core, and Go took about ten times as many updates there.

## Another language

The Geyser API is plain gRPC, so any language with gRPC can read it: the messages are in [`proto/yellowstone`](../proto/yellowstone/README.md). What an SDK adds is what happens when the connection breaks. The [stream cases](../bench/cases/README.md) test that for a client in any language. If you want one here, [open an issue](https://github.com/ValidatorsDAO/solana-stream/issues).

[Back to README](../README.md)
