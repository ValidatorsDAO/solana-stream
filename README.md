# Solana Stream SDK

[![ERPC Solana Stream SDK. Your language. Built for speed. Solana streams in Rust, Go, TypeScript, and Python. The four language logos next to a metal and green crystal module engraved STREAM.](docs/assets/solana-stream-hero.png)][solana-stream-start]

**Real-time Solana data for Rust, Go, TypeScript, and Python.**

Build indexers, monitors, and event-driven applications with **Geyser gRPC**, **Shreds gRPC**, **Shreds QUIC**, or **UDP Shreds**. One open-source repository with SDKs, working clients, and protocol migration guides.

[![Rust crate](https://img.shields.io/crates/v/solana-stream-sdk?label=Rust%20crate)](https://crates.io/crates/solana-stream-sdk)
[![TypeScript package](https://img.shields.io/npm/v/@validators-dao/solana-stream-sdk?label=TypeScript%20npm)](https://www.npmjs.com/package/@validators-dao/solana-stream-sdk)
[![Python package](https://img.shields.io/pypi/v/solana-stream-sdk?label=Python%20PyPI)](https://pypi.org/project/solana-stream-sdk/)
[![Go module](https://pkg.go.dev/badge/github.com/ValidatorsDAO/solana-stream/package/go.svg)](https://pkg.go.dev/github.com/ValidatorsDAO/solana-stream/package/go)
[![Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE.txt)

[Choose a language](#choose-your-language) · [Choose a stream](#choose-your-stream) · [Quick start](#quick-start) · [Documentation](#documentation) · [Releases](#versions-and-compatibility)

## Choose your language

You do not have to learn Rust to work with Solana data. Start in the language you already use.

| Language | Good for | Streams | Start here |
| --- | --- | --- | --- |
| **Python** | Services, data pipelines, and bots with `asyncio`. Installs with `pip`, without a compiler | Geyser gRPC, Shreds gRPC, Shreds QUIC | [Starter](client/geyser-py/README.md) · [SDK](package/python/README.md) |
| **Go** | Backend services and workers. No cgo, one binary | Geyser gRPC, Shreds gRPC, Shreds QUIC | [Starter](client/geyser-go/README.md) · [SDK](package/go/README.md) |
| **TypeScript** | Node.js services and bots, with a native core that npm installs | Geyser gRPC, Shreds gRPC, Shreds QUIC | [Starter](client/geyser-ts/README.md) · [SDK](package/solana-stream-sdk/README.md) |
| **Rust** | The lowest delay and the most control | All, with UDP Shreds | [Starter](client/geyser-rs/README.md) · [SDK](crate/solana-stream-sdk/README.md) |

Each Geyser starter connects again after a cut, goes on where the stream stopped, and says when updates may be missing. In Python and Go, the SDK itself does that. [Languages](docs/languages.md) has an example for each and what sets them apart. New to Solana? [Geyser basics](docs/geyser-basics.md) explains the few words you need.

## Choose your stream

| Stream | Best for | Language | Working example |
| --- | --- | --- | --- |
| **Geyser gRPC** | Structured transactions, accounts, slots, and blocks with server-side filters and resilient subscriptions | Python / Go / TypeScript / Rust | [Python](client/geyser-py/README.md) · [Go](client/geyser-go/README.md) · [TypeScript](client/geyser-ts/README.md) · [Rust](client/geyser-rs/README.md) |
| **Shreds gRPC** | Receiving and decoding shred-derived entries over gRPC with server-side address filtering | Python / Go / TypeScript / Rust | [Python](client/shreds-py/README.md) · [Go](client/shreds-go/README.md) · [TypeScript](client/shreds-ts/README.md) · [Rust](client/shreds-rs/README.md) |
| **Shreds QUIC** | Filtered Solana transactions over QUIC on UDP port 443 (TLS 1.3) with `0 ms` Head-of-Line blocking (`1 tx = 1 QUIC Datagram`) | Python / Go / TypeScript / Rust | [Python](client/shreds-py/README.md) · [Go](client/shreds-go/README.md) · [TypeScript](package/solana-stream-sdk/README.md#server-side-filtering--shreds-quic) · [Rust](crate/solana-stream-sdk/README.md#shredsquicclient--shredsfilter) |
| **UDP Shreds** | Packet-level Solana data for latency-sensitive custom processing, where packet loss and incomplete data can be handled | Rust | [Receiver](client/shreds-udp-rs/README.md) · [Integration guide](docs/udp-shreds.md) |

**New to Solana streams? Start with Geyser gRPC.** It offers structured updates and supported subscription filters. Choose Shreds when you need the lower-level data path and understand the trade-offs.

This repository contains **client libraries and examples**, not a hosted data service. Bring a compatible stream endpoint or UDP forwarding source. [ERPC](https://dashboard.erpc.global/en) is one option; other compatible providers can be used.

## Quick start

### 1. Python: run the Geyser client

Requires **Python 3.11+** and access to a Geyser gRPC endpoint.

```bash
git clone https://github.com/ValidatorsDAO/solana-stream.git
cd solana-stream/client/geyser-py

python3 -m venv .venv && source .venv/bin/activate
pip install -r requirements.txt

cp .env.example .env
# Set GEYSER_ENDPOINT; add X_TOKEN if your provider requires it.

python main.py
```

It prints the transactions of a program as they happen. [Filters and handlers](client/geyser-py/README.md).

### 2. Go: run the Geyser client

Requires **Go 1.26+** and access to a Geyser gRPC endpoint.

```bash
git clone https://github.com/ValidatorsDAO/solana-stream.git
cd solana-stream/client/geyser-go

cp .env.example .env
# Set GEYSER_ENDPOINT; add X_TOKEN if your provider requires it.

go run .
```

It does the same as the Python one. [Filters and handlers](client/geyser-go/README.md).

For transactions before they have a result, run the Shreds clients in the same way: [Python](client/shreds-py/README.md) · [Go](client/shreds-go/README.md).

### 3. TypeScript: run the Geyser client

Requires **Node.js 22+** and **pnpm**. The source workspace uses pnpm 11.

```bash
git clone https://github.com/ValidatorsDAO/solana-stream.git
cd solana-stream
pnpm install

cp client/geyser-ts/.env.example client/geyser-ts/.env
# Set GEYSER_ENDPOINT and SOLANA_RPC_ENDPOINT; add X_TOKEN if your provider requires it.

pnpm -F @validators-dao/solana-stream-sdk build
pnpm -F geyser-ts dev
```

The example includes reconnect handling, stream resumption, bounded processing, and transaction/account handlers. [Configuration and application hooks](client/geyser-ts/README.md).

For an existing TypeScript project, install the published library with `pnpm add @validators-dao/solana-stream-sdk@4.6.1`. Name the version: without one, pnpm 11 and 12 take the newest that is more than 24 hours old. See the [package API and examples](package/solana-stream-sdk/README.md).

### 4. Rust: run the Shreds gRPC client

Requires **Rust 1.99.1+** and access to a Shreds gRPC endpoint.

```bash
git clone https://github.com/ValidatorsDAO/solana-stream.git
cd solana-stream/client/shreds-rs

cp .env.example .env
# Replace SHREDS_ENDPOINT and SOLANA_RPC_ENDPOINT with your own endpoints.

cargo run
```

For a Rust application, add `solana-stream-sdk = "6.3.1"` to your `Cargo.toml`, then follow the [Shreds example](client/shreds-rs/README.md) or [Geyser example](client/geyser-rs/README.md).

### 5. Rust: receive UDP Shreds

If you have a UDP Shreds source, set the listener in [`settings.jsonc`](client/shreds-udp-rs/settings.jsonc) and forward packets to its IP and port:

```bash
# From the repository root
cargo run -p shreds-udp-rs --bin generic_logger
```

The workspace receiver and standalone UDP starter default to erasure recovery for coverage. To prioritize first observations across multiple feeds, set `SHREDS_UDP_RECOVERY_MODE=data-only` and accept that gaps may cost detections. See [choosing a recovery mode](docs/udp-shreds.md#choose-a-recovery-mode) for the trade-off and version availability.

This is a **listener**, not a data-source simulator; output requires incoming packets. The [UDP integration guide](docs/udp-shreds.md) covers configuration, assembly, custom handlers, and signature verification.

## Built for streaming applications

- **Resilient Geyser subscriptions:** Python `subscribe_geyser`, Go `SubscribeGeyser`, TypeScript `subscribeWithReconnect`, and Rust `subscribe_with_reconnect` expose disconnections and partial banks, with replay support. Consumers must handle replayed updates idempotently.
- **Modern Solana data formats:** Supports Transaction v1 and Alpenglow block markers; see the [compatibility notes](#versions-and-compatibility).
- **High-throughput Rust gRPC configuration:** Rust SDK 5.0 and later uses 16 MiB HTTP/2 receive windows for `ShredstreamClient::connect`; use `tune_geyser_grpc_builder` for the upstream Geyser builder.
- **Composable UDP processing:** The Rust `udp` feature offers shred decoding, fixed 32:32 FEC recovery, deshredding, program watchers, and custom sinks without pulling `solana-ledger` into consumer builds.

[Performance measurements and methodology](docs/performance.md) include the scope and limitations of the published local benchmarks.

## Versions and compatibility

| Package | Published version (as of 2027-01-02) | Notes |
| --- | --- | --- |
| [`solana-stream-sdk`](https://crates.io/crates/solana-stream-sdk/6.3.1) (Rust) | **6.3.1** | `ShredsQuicClient`, unified `ShredsFilter` builders across Shredstream gRPC and Shreds QUIC, automatic `zstd`/`gzip` gRPC decompression, and two-slab UDP FEC recovery on Agave 4.5.2 crates. [v6 migration](docs/migration-v6.md) · [UDP guide](docs/udp-shreds.md) |
| [`@validators-dao/solana-stream-sdk`](https://www.npmjs.com/package/@validators-dao/solana-stream-sdk) (TypeScript) | **4.6.1** | From 4.6.0: a `/shreds` entry without the Geyser client, which loads on Linux ARM64. From 4.5.0: `subscribeShredsQuic`, unified `shredsFilter` / `toShredsRequest`, `decodeTransaction`, zero-scratch `v1` instruction header decoding, and `zstd` Shreds gRPC decompression. [Changes](CHANGELOG.md#typescript-sdk-460---2026-12-31) |
| [`@validators-dao/solana-shreds-client`](https://www.npmjs.com/package/@validators-dao/solana-shreds-client/v/2.4.0) (Node native) | **2.4.0** | `ShredsQuicNativeClient`, Shreds gRPC `zstd` decompression, binary/JSON entry streams, and batched Geyser updates. The TypeScript SDK 4.6.1 installs it. Includes native binaries for Linux and macOS on x64 and ARM64. |
| [`solana-stream-sdk`](https://pypi.org/project/solana-stream-sdk/) (Python) | **0.2.1** | Geyser gRPC with reconnect, replay, and a notice of missed updates. From 0.2.0: Shreds gRPC and Shreds QUIC, and `decode_transaction`. [Guide](package/python/README.md) |
| [`package/go`](https://pkg.go.dev/github.com/ValidatorsDAO/solana-stream/package/go) (Go) | **0.2.0** | The same for Go. [Guide](package/go/README.md) |

The packages follow independent version lines. Check the package-registry badges above for newer releases. Rust SDK 6 requires Rust **1.99.1+**. TypeScript requires Node.js **22+**, Python **3.11+**, and Go **1.26+**.

### Important behavior

- **Server-side Shreds gRPC, Shreds QUIC & Geyser gRPC filters:** Shreds gRPC and Shreds QUIC support pre-execution server-side transaction address filtering (`accountInclude`, `accountExclude`, `accountRequired`, `signature`) and static `accounts.account` matching at `Processed` commitment; post-execution status (`failed`) and account data filters require Geyser gRPC.
- **UDP is not finality:** Packets may be lost or out of order, and observations may contain failed transactions. The sample UDP receive loop does **not verify leader signatures** by default. See [verification guidance](docs/migration-v5.md#leader-signatures).
- **Reconnects may replay data:** Handle `Disconnected` events, discard partial-bank state, and make application processing idempotent.
- **Flow control is not a server-limit bypass:** Larger HTTP/2 receive windows do not fix a slow consumer or override upstream constraints.

## Documentation

| Topic | Guide |
| --- | --- |
| Getting started | [Languages](docs/languages.md) · [Geyser basics for developers new to Solana](docs/geyser-basics.md) |
| Geyser gRPC | [Python client](client/geyser-py/README.md) · [Go client](client/geyser-go/README.md) · [TypeScript client](client/geyser-ts/README.md) · [Rust client](client/geyser-rs/README.md) |
| Shreds gRPC & QUIC | [Python client](client/shreds-py/README.md) · [Go client](client/shreds-go/README.md) · [TypeScript client](client/shreds-ts/README.md) · [Rust client](client/shreds-rs/README.md) · [TypeScript QUIC & filters](package/solana-stream-sdk/README.md#server-side-filtering--shreds-quic) · [Rust QUIC & filters](crate/solana-stream-sdk/README.md#shredsquicclient--shredsfilter) |
| UDP Shreds | [Integration and operational guide](docs/udp-shreds.md) · [Rust receiver sample](client/shreds-udp-rs/README.md) |
| Protocol upgrades | [Rust v6 migration](docs/migration-v6.md) · [v5 migration](docs/migration-v5.md) · [v4 migration](docs/migration-v4.md) · [Alpenglow](docs/alpenglow.md) · [Transaction v1](docs/transaction-v1.md) |
| Performance | [Benchmarks and gRPC flow control](docs/performance.md) |
| SDK packages | [Python package](package/python/README.md) · [Go module](package/go/README.md) · [TypeScript package](package/solana-stream-sdk/README.md) · [Rust crate](crate/solana-stream-sdk/README.md) |
| Release history | [Changelog](CHANGELOG.md) · [GitHub releases](https://github.com/ValidatorsDAO/solana-stream/releases) |

## Contributing and support

Issues, fixes, and improvements are welcome. See [Contributing](CONTRIBUTING.md), [Security](SECURITY.md), and the [Code of Conduct](CODE_OF_CONDUCT.md). Report SDK bugs through [GitHub Issues](https://github.com/ValidatorsDAO/solana-stream/issues); for ERPC account or endpoint support, use the [ERPC dashboard](https://dashboard.erpc.global/en).

Maintained by [Validators DAO](https://github.com/ValidatorsDAO). Licensed under [Apache-2.0](LICENSE.txt). [Powered by Solana](https://solana.com/).

The [ERPC key visual](docs/assets/solana-stream-hero.png) and the
[social preview](docs/assets/solana-stream-social-preview.png) are covered by the
[ELSOUL LABO brand notice](LICENSES/LicenseRef-ELSOUL-LABO-Brand.txt).

The language logos in them belong to their owners, who do not endorse this
project. The Python logo is a trademark of the Python Software Foundation. The
[Go gopher](https://go.dev/blog/gopher) was designed by Renee French and is
licensed under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). The
TypeScript logo belongs to Microsoft. The Rust logo is owned by the
[Rust Foundation](https://rustfoundation.org/policy/rust-trademark-policy/) and
distributed under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/);
the white fill and outline are added here.

[solana-stream-start]: #quick-start
