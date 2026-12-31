# Solana Stream SDK for Go

Real-time Solana data for Go: transactions, accounts, slots and blocks from a Yellowstone (Geyser) gRPC server, as they happen.

- **It keeps going.** After a cut or a silence it connects again and goes on where it stopped. It tells you when updates may be missing.
- **It drops nothing.** If your code is slower than the updates, the stream waits for it.
- **It is plain Go.** There is no cgo, so `go get` is enough and cross-compiling works as always.

New to Solana? [Geyser basics](../../docs/geyser-basics.md) explains the few words you need. To start from a program that runs, take the [starter](../../client/geyser-go/README.md).

## Install

Go 1.26 or later:

```bash
go get github.com/ValidatorsDAO/solana-stream/package/go
```

You also need the address of a Geyser gRPC server. [ERPC](https://dashboard.erpc.global/en) has them, and so do other providers.

## Use

```go
package main

import (
	"context"
	"fmt"
	"log"

	"google.golang.org/protobuf/proto"

	solanastream "github.com/ValidatorsDAO/solana-stream/package/go"
	"github.com/ValidatorsDAO/solana-stream/package/go/geyser"
)

const usdc = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"

func main() {
	config := solanastream.GeyserConfig{Endpoint: "http://your-endpoint:10000"}
	request := &geyser.SubscribeRequest{
		Transactions: map[string]*geyser.SubscribeRequestFilterTransactions{
			"usdc": {Vote: proto.Bool(false), Failed: proto.Bool(false), AccountInclude: []string{usdc}},
		},
		Commitment: geyser.CommitmentLevel_CONFIRMED.Enum(),
	}
	stream, err := solanastream.SubscribeGeyser(context.Background(), config, request)
	if err != nil {
		log.Fatal(err)
	}
	defer stream.Close()

	for {
		event, err := stream.Recv()
		if err != nil {
			log.Fatal(err)
		}
		switch {
		case event.Update.GetTransaction() != nil:
			update := event.Update.GetTransaction()
			fmt.Println(update.Slot, solanastream.Base58(update.Transaction.Signature))
		case event.Disconnected != nil:
			fmt.Println("connecting again:", event.Disconnected.Err)
		case event.UpdatesLost != nil:
			fmt.Println("updates may be missing")
		}
	}
}
```

If your provider gave you a token, set `XToken` in the config. An address with `https://` uses TLS.

## Events

One field of an `Event` is set:

| Field | What it says | What to do |
| --- | --- | --- |
| `Update` | An update that your filters asked for. `GetTransaction()`, `GetAccount()`, `GetSlot()`, `GetBlockMeta()` and so on return what is in it, or nil | Your work. The same update can come again after a reconnect, so make that safe: with the signature as a unique key, for example |
| `Disconnected` | The connection ended or could not be opened, and the stream connects again by itself. It has `Err`, `PartialBanks` and `ReplayFromSlot` | Often nothing. If you add something up for each slot, drop what you have for the slots in `PartialBanks`: they come again as a whole |
| `UpdatesLost` | Updates may be missing, and nothing sends them again. It comes after a cut that was longer than the server keeps slots, about a minute | If you keep a state, load it again, over RPC for example |

`Recv` returns an error when the context ended, or when the server refuses the request, because of a wrong token or too many addresses for example. Trying the same again would not help. `status.Code(err)` is the gRPC status.

## Good to know

- **Change the filters** of an open stream with `stream.SetRequest(request)`.
- **Take as long as you need** between two calls of `Recv`. Up to 64 MiB of updates wait in the program, and after that the server has to wait. If you are slower for long, the server ends the connection. The stream then goes on where it was, or says that updates are lost.
- **Call `Recv` from one goroutine at a time.** To work on several updates at once, send them to workers through a channel.
- **`IdleTimeout`** (30 seconds) is how long nothing may arrive before the stream connects again. Servers send a ping every 10 seconds, so keep it above 20.
- **`MaxRetries`** (no limit) ends the stream with the error after so many reconnects in a row that got nowhere. The first one comes after 0.1 seconds, and the waits double up to 30.
- **`DialOptions`** go to gRPC, for a proxy or your own certificates.
- With `CommitmentLevel_FINALIZED`, the stream goes on from the last finalized slot, so that nothing is left out.
- The SDK does not write logs and reads no environment variables.

## Limits

- Geyser gRPC only. Shreds are in the [Rust and TypeScript SDKs](../../docs/languages.md) for now.
- [Measurements, and how to repeat them](../../docs/performance.md#python-and-go)

[Changelog](../../CHANGELOG.md) · [Issues](https://github.com/ValidatorsDAO/solana-stream/issues) · Apache-2.0
