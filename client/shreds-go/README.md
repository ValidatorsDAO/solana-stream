# Shreds starter for Go

Prints the transactions of a Solana program as the leader sends them out, before they have a result. Copy this folder and put your own logic in. The connection and the reconnects are taken care of.

New to Solana? Start with the [Geyser starter](../geyser-go/README.md). Geyser says what a transaction did. Shreds are earlier, and some of their transactions fail.

## Run it

You need Go 1.26 or later, and a Shreds endpoint. [ERPC](https://dashboard.erpc.global/en) has them. No C compiler is needed.

```bash
git clone https://github.com/ValidatorsDAO/solana-stream.git
cd solana-stream/client/shreds-go

cp .env.example .env               # Then set SHREDS_ENDPOINT in .env.
go run .
```

```text
2026/12/31 12:00:00 slot 485402241: 5h6xBEauJ3PK6SWCZ1PGjBvj8vDdWG3KpwATGy1ARAXFSDwt8GFXM7W5Ncn16wmqokgpiKRLuS83KUxyZyv2sUYv, 5 instructions
```

`Ctrl+C` stops it.

The endpoint says which way the transactions come:

| `SHREDS_ENDPOINT` | Stream | When a packet is lost |
| --- | --- | --- |
| `quic://host` | Shreds QUIC | The others go on. The transaction in it may not come, and nobody can tell you |
| `http://host`, `https://host` | Shreds gRPC | It is sent again, and all that follow wait for it |

Inside this repository, [`go.work`](../../go.work) takes the SDK from `package/go`. A copy of this folder outside the repository uses the published version in `go.mod`.

## Make it yours

| File | What you do there |
| --- | --- |
| [`filters.go`](filters.go) | Choose the addresses |
| [`main.go`](main.go) | Put your logic into `onTransaction` and `onTransactionsLost` |
| [`settings.go`](settings.go) | Read more settings from `.env` |

- **Be quick in a handler.** The server does not wait for you. Up to 64 MiB wait in the program. After that some are left out, and `onTransactionsLost` is called. Hand slow work to goroutines through a channel with a limit.
- **Nothing is sent again.** After a cut, the stream goes on with what is new, and `onTransactionsLost` is called.
- **Do not act twice** on the same transaction: keep its signature if that would be a problem.
- An error that a handler returns ends the program, so that you see it. Handle the ones that you can live with.
- On Linux, give the socket room for bursts when you use QUIC: `sudo sysctl -w net.core.rmem_max=8388608`.

## Test it without an endpoint

The repository has a server that cuts the connection, falls silent and refuses. This runs your program against it over gRPC (it needs Rust and Python once):

```bash
# From the root of the repository
cargo build -p stream-cases
go build -o shreds-go ./client/shreds-go
python3 bench/cases/starter.py --shreds ./shreds-go
```

## More

[The Go SDK](../../package/go/README.md#shreds) · [All languages](../../docs/languages.md) · [Changelog](../../CHANGELOG.md)
