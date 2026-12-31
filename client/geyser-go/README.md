# Geyser starter for Go

Prints the transactions of a Solana program as they happen. Copy this folder and put your own logic in. The connection, the reconnects and the repeated updates are taken care of.

New to Solana? [Geyser basics](../../docs/geyser-basics.md) explains the few words you need.

## Run it

You need Go 1.26 or later, and a Yellowstone (Geyser) gRPC endpoint. [ERPC](https://dashboard.erpc.global/en) has them, and so do other providers. No C compiler is needed.

```bash
git clone https://github.com/ValidatorsDAO/solana-stream.git
cd solana-stream/client/geyser-go

cp .env.example .env               # Then set GEYSER_ENDPOINT in .env.
go run .
```

```text
2026/12/31 12:00:00 slot 485402241: 5h6xBEauJ3PK6SWCZ1PGjBvj8vDdWG3KpwATGy1ARAXFSDwt8GFXM7W5Ncn16wmqokgpiKRLuS83KUxyZyv2sUYv
```

`Ctrl+C` stops it.

Inside this repository, [`go.work`](../../go.work) takes the SDK from `package/go`. The SDK has no published version yet, so a copy of this folder outside the repository does not build until it has one.

## Make it yours

| File | What you do there |
| --- | --- |
| [`filters.go`](filters.go) | Choose what the server sends: programs, accounts, slots, blocks |
| [`main.go`](main.go) | Put your logic into `onTransaction`, `onAccount` and `onUpdatesLost` |
| [`seen.go`](seen.go) | Nothing. It leaves out transactions that the server sends again |
| [`settings.go`](settings.go) | Read more settings from `.env` |

- The next update waits until a handler returns, and none is dropped. To work on several at once, hand them to goroutines through a channel with a limit.
- An error that a handler returns ends the program, so that you see it. Handle the ones that you can live with.
- If you are slower than the updates for long, the server ends the connection. The stream goes on where it was. If the server no longer has those slots, `onUpdatesLost` is called.

## Test it without an endpoint

The repository has a server that cuts the connection, repeats updates and forgets slots. This runs your program against it (it needs Rust and Python once):

```bash
# From the root of the repository
cargo build -p stream-cases
go build -o geyser-go ./client/geyser-go
python3 bench/cases/starter.py ./geyser-go
```

## More

[The Go SDK](../../package/go/README.md) · [All languages](../../docs/languages.md) · [Changelog](../../CHANGELOG.md)
