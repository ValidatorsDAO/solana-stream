# Changelog

## Unreleased

- `stream-cases` takes a port whose number is free for UDP too. It ended at once when another program had that one, and a test of the Python SDK failed in CI.
- The stream cases play the Shreds cases over QUIC too, with real transactions, and `shreds-limit` is new.
- The starters `client/shreds-py` and `client/shreds-go` print the transactions of a program as the leader sends them out, over QUIC or gRPC. `bench/cases/starter.py --shreds` plays the Shreds cases to them.
- The starters `client/geyser-py` and `client/geyser-go` print the transactions of a program and handle each once. `bench/cases/starter.py` plays the cases to a starter in any language.
- [Languages](docs/languages.md) and [Geyser basics](docs/geyser-basics.md) are new. They are for developers who know Python, Go or TypeScript and are new to Solana.
- The Rust starters `geyser-rs`, `shreds-rs`, `shreds-udp-rs` and `trade-app` move to the published SDK 6.3.1 and need Rust 1.99.1 or later. If you copied `geyser-rs` or `shreds-rs` before and raise the SDK to 6, raise `solana-rpc-client` to `=4.5.2` too: with the old pin, Cargo finds no version that fits.
- `shreds-ts` imports from `@validators-dao/solana-stream-sdk/shreds`, so it runs on Linux ARM64 (glibc) too.
- `shreds-ts` subscribes again when the stream ends, cannot be opened or falls silent, and logs why. It stopped receiving without a word before. It uses `subscribeShreds`, and its commented example of decoding uses `decodeEntries`.
- `shreds-rs` subscribes again when the stream ends, fails, falls silent for 30 s or cannot be opened, and logs why. Before, it stopped receiving and kept running.
- The Release workflow can publish the native Shreds client, from the tarball that the Native Shreds package workflow built and tested on the same commit. The TypeScript SDK now names the published version of the native client that it depends on.
- `geyser-ts` and `shreds-ts` install the TypeScript SDK 4.6.1. Their `pnpm-workspace.yaml` no longer overrides the native Shreds client, and `geyser-ts` takes the 16 MiB receive windows from the SDK. If you copied a starter before, set the SDK to 4.6.1 and remove the `overrides`.
- The Geyser starters come back after a long cut (`geyser-ts`, `geyser-rs`, `trade-app`, and `client/geyser-ts`, `client/geyser-rs`). A server replays a bounded window (150 slots by default, about a minute). After a longer cut it answers the `from_slot` of the runner with `OUT_OF_RANGE`, and the runner asked for the same slot forever, so no update arrived again. `geyser-ts` and `geyser-rs` now continue from the oldest slot the server has, or at the live tip when that is gone as well, and tell the handler that updates may be missing: `onUpdatesLost`, or `StreamEvent::UpdatesLost`. Load the current state again there. `trade-app` continues at the live tip and logs a warning. The runners know the refusals of Yellowstone gRPC (a server without a replay window included), Richat and LaserStream.
- The same starters subscribe again after 30 s without any message, the server's 10 s pings included. A connection that stopped delivering without an error went unnoticed. When banks were still arriving, the handler gets a `Disconnected` event that lists them. For 2 minutes after a silence, counted from the first answer of the server, `RESOURCE_EXHAUSTED` does not stop the runner: a limit on streams can still count the old connection. `geyser-ts` takes `idleTimeoutMs`.
- `geyser-ts` and `geyser-rs` resume from the slot the stream named when it dropped. With filters that match rarely, the last update can be older than the server's window even after a short cut. Before the first update, they resume from the slot the server reports when the stream starts (`GetSlot`); without one, the handler is told that updates may be missing. In `geyser-ts`, a `fromSlot` in your request now applies to the first subscription only; later ones continue where the stream stopped.
- In `geyser-rs`, the channel to the receiver carries the starter's own `StreamEvent` instead of `GeyserReconnectEvent`, `run_geyser_stream` keeps track of its position itself (it no longer takes `tracked_slot`), and updates may be up to 64 MiB instead of 4 MiB. In `trade-app`, the reconnect delay starts over after a stream that made progress; it kept growing, up to a minute and more.
- The two native npm packages are built from a `Cargo.lock` in the repository, with `--locked`, and `cargo deny` checks it. Each build used to choose the newest versions that fit, which nothing had checked: 101 versions in the lockfile of the Shreds client 2.2.0 are not in the one of the workspace. It is 13 now.
- The npm part of the Release workflow builds, tests and packs in a job without a publishing identity. A second job publishes that tarball after the `release` environment's approval. Its dry run no longer waits for the approval.
- Updated `serde_json` to 1.0.157 in the workspace lockfile (RUSTSEC-2026-0649, -0650 and -0659), and five crates whose locked versions were yanked.
- The code of the Rust and TypeScript starters in `temp-release/` is now a copy of `client/`, and CI compares them. `geyser-rs` no longer declares six crates that its source does not use.
- The Geyser TypeScript starter serializes asynchronous handlers and bounds outstanding work. [Benchmarks](docs/performance.md).
- `trade-app` keeps API keys and passwords in URLs out of its log, its trade history and its Discord messages. It wrote RPC errors with the URL of the request, and with `RUST_LOG=info` the RPC endpoints and the Redis URL at every start. If you copied this starter before, take the change over, and replace a key that is in a log or a message that others can read.
- The maintained trade starter can restore positions using an operator-supplied paginated discovery adapter with finalized point reads. Configure it before moving to an RPC backend that removes the v4 account scans. [Position restore](temp-release/trade-app/README.md#position-restore).
- Updated npm dependency resolutions and the standalone trade starter's security floors.
- `temp-release/shreds-udp-rs` (served by `slv bot init`) moved to the published SDK 5.0.0 in November: its `Cargo.toml` drops `solana-ledger` and the rust-rocksdb `[patch.crates-io]`, and its README says that the sample's receive loops do not check leader signatures and where to add the check. The starters' CI job no longer installs libclang and runs the udp dependency gate on the SDK's part of this starter's graph, resolved from the published crate.
- The Rust starters `geyser-rs`, `shreds-rs` and `trade-app` moved to the published SDK 5.0.0 in November (`trade-app` keeps its own version, 1.0.0). `geyser-rs` takes the 16 MiB gRPC windows from the SDK's `tune_geyser_grpc_builder` instead of its own copy; `shreds-rs` gets them from `ShredstreamClient::connect`. `shreds-udp-rs` no longer declares `futures`, `solana-entry`, `solana-rpc-client` and `solana-transaction`, and `shreds-rs` no longer declares `solana-entry`: their source does not use them. (`geyser-rs` and `shreds-rs` use `solana-rpc-client` themselves and kept it at `=4.4.1`, the version SDK 5.0.0 pins.)

## Python SDK 0.2.1 - 2027-01-02

Published from commit `66359a64`. Update if you receive Shreds QUIC in Python. Programs for 0.2.0 run without a change.

- Far fewer large transactions are lost over Shreds QUIC when many arrive together. Each one larger than about 1,400 bytes comes in a QUIC stream of its own. The client let the server open 128 at once, and now lets it open 1,024. Of the Pump.fun transactions that the Go SDK received on the same Linux machine in 45 s, 0.2.0 missed 1,594 of 86,434, and 0.2.1 missed 1 of 75,747 in the run before. At busier times, 0.2.1 and the Go SDK each missed up to 3 of 100: a server drops what it cannot send at once, and nothing tells the client. A computer that is short of CPU loses far more: on a Mac under heavy load, 0.2.1 missed 12,272 of 71,278. Do not rely on Shreds QUIC alone if you need every transaction.
- A `quic://` endpoint whose host name cannot exist, such as `quic://a..b`, is a `ValueError` at once, as other wrong endpoints are. International host names work.

- **Python:** [package](https://pypi.org/project/solana-stream-sdk/0.2.1/). The wheel has SHA-256 `7bdb2d6364bd736ee8f69e69d6343658b9a85aecacff85574b010e7499465faa` and the source archive `18a7fe9b8922aba8c2dbc84b4015df1b92f03c31490d60c94348820791e4d314`. [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/53323092790)

## Python SDK 0.2.0 and Go SDK 0.2.0 - 2027-01-02

Published from commit `7e1be641`. Programs for 0.1 run without a change.

- **Shreds in Python and Go.** `subscribe_shreds` and `SubscribeShreds` bring transactions as the leader sends them out, over Shreds QUIC (`quic://`) and Shreds gRPC (`http://`, `https://`). They connect again after a cut, and say when transactions may be missing. Python needs `solana-stream-sdk[quic]` for QUIC. [Python](package/python/README.md#shreds) · [Go](package/go/README.md#shreds)
- `decode_transaction` of the Python SDK and `DecodeTransaction` of the Go SDK read the accounts and the instructions of a transaction: legacy, version 0 and version 1. They agree with `decodeTransaction` of the TypeScript SDK on 64 mainnet transactions and on 60,000 damaged copies of them.
- The error of the Python SDK is called `StreamError`, because Shreds have it too. `GeyserError` is the same class and keeps working.

- **Python:** [package](https://pypi.org/project/solana-stream-sdk/0.2.0/). The wheel has SHA-256 `809e9708183c2baaf0ffb0afdc62ca45759247d7f4b9794481648d255ce327ad` and the source archive `135fae0310234308f8b6151c0e668cddde59a8b9891c5eef7da4e362c336d4f7`. [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/53301812567)
- **Go:** [module](https://pkg.go.dev/github.com/ValidatorsDAO/solana-stream/package/go@v0.2.0), the tag `package/go/v0.2.0`. [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/53302339161)

## Python and Go SDKs 0.1.1, TypeScript SDK 4.6.1 and Rust SDK 6.3.1 - 2027-01-02

Published from commit `efba85dc`. The APIs are the same as before.

- `Base58` of the Go SDK and `base58` of the Python SDK are faster and return the same text. On a Ryzen 9 5950X, a signature takes 0.35 µs instead of 4.6 µs in Go 1.26, and 4.7 µs instead of 8.7 µs in Python 3.14.
- `bs58.encode` of the TypeScript SDK and `signature_bs58()` of the Rust SDK are faster and return the same text. On a Ryzen 9 5950X, a signature takes 2.5 µs instead of 10.3 µs in Node.js 24, and 0.22 µs instead of 4.2 µs in Rust. The Rust SDK no longer depends on `bs58`.

- **Python:** [package](https://pypi.org/project/solana-stream-sdk/0.1.1/). The wheel has SHA-256 `0dc81c6e72a7fdd4d9fce3e7d637700e390a27f1ab6d8013500980f0643086c3` and the source archive `202352c63e48ad795c8d49fdab384b39d8e615ac40280f042bff745bb4c11fc2`. [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/53293440685)
- **Go:** [module](https://pkg.go.dev/github.com/ValidatorsDAO/solana-stream/package/go@v0.1.1), the tag `package/go/v0.1.1`. [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/53293514584)
- **TypeScript:** [package](https://www.npmjs.com/package/@validators-dao/solana-stream-sdk/v/4.6.1), with a provenance statement. The registry tarball has SHA-256 `ca59674a762969c7f0f2c13bd2b25399ebf89cb244f35df0c2631faaa5e35be2`. [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/53289838216)
- **Rust:** [crate](https://crates.io/crates/solana-stream-sdk/6.3.1). The registry archive has SHA-256 `905378a35495099de91235684ce0410a632109de377ab43d42c4b20a2c193622`. [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/53289821980)

## Python SDK 0.1.0 and Go SDK 0.1.0 - 2026-12-31

Published from commit `6574576d`. [Python package](https://pypi.org/project/solana-stream-sdk/0.1.0/) · [Go module](https://pkg.go.dev/github.com/ValidatorsDAO/solana-stream/package/go@v0.1.0)

- **Python:** `pip install solana-stream-sdk`, published with PyPI trusted publishing and attestations. The wheel has SHA-256 `367ca08004a877cd138f843e5c448a600c97462f501aadae8f6cde12bb377428` and the source archive `98091cc7090739d29f4c12dba1729752b37a57917c741d2e9dc4611abbaadf51`. [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/53024059966)
- **Go:** `go get github.com/ValidatorsDAO/solana-stream/package/go`, published as the tag `package/go/v0.1.0`. [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/53024943440)

`subscribe_geyser` and `SubscribeGeyser` open a Geyser gRPC subscription that connects again after a cut or a silence of 30 s, goes on from the last settled slot and says when updates may be missing (`UpdatesLost`). They pass the Geyser cases of `bench/cases`. [Python](package/python/README.md) · [Go](package/go/README.md)

## TypeScript SDK 4.6.0 - 2026-12-31

Published from commit `d0dc5562` using npm trusted publishing, with a provenance statement. The registry tarball has SHA-256 `7284275c1e44cc83987e8fa32b89510ac135a2e7fabeff75c7e1fe4fef3943ad`. [Package](https://www.npmjs.com/package/@validators-dao/solana-stream-sdk/v/4.6.0) · [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/52974379116)

- `@validators-dao/solana-stream-sdk/shreds` is new. It has the Shreds clients, the filters and the decoders without the Geyser client, so Shreds work on Linux ARM64 (glibc). There, importing the SDK failed, because `@triton-one/yellowstone-grpc` has no binary for that platform. The main entry exports what it did before.
- `package.json` has an `exports` map. `dist/*` and `package.json` can still be imported.

## TypeScript SDK 4.5.0 - 2026-12-30

Published from commit `0293b5ce` using npm trusted publishing, with a provenance statement. The registry tarball has SHA-256 `b667c37cc63351e103d162bfc7e25290fac8a6ec7d54ab410ec709f51469d4cd`. [Package](https://www.npmjs.com/package/@validators-dao/solana-stream-sdk/v/4.5.0) · [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/52759685323)

- `subscribeShredsQuic` is new. It streams server-filtered Solana transactions over ERPC Shreds QUIC (`erpc-shreds-quic-v1`, TLS 1.3 over UDP port 443) through `ShredsQuicNativeClient` of `@validators-dao/solana-shreds-client` 2.4.0, delivering compact transactions as independent QUIC Datagrams (`0 ms` Head-of-Line blocking) and oversized transactions on unidirectional QUIC streams.
- `shredsFilter` (`shredsFilter.forAccounts`, `shredsFilter.transactions`) and `toShredsRequest` build server-side address filters shared across `subscribeShreds` and `subscribeShredsQuic`, and `subscribeShreds` accepts an ergonomic `filter` option alongside `request`.
- `decodeTransaction` decodes a single serialized transaction (`legacy`, `0`, or SIMD-0385 `1`), and `decodeEntries` reads contiguous `v1` instruction headers directly from the input view without scratch allocations.

## Native Shreds client 2.4.0 - 2026-12-30

Published from commit `9acad28a` using npm trusted publishing, with a provenance statement. The registry tarball has SHA-256 `d9f6826c286d7f7ee7f85da18c756b516ef403377f440fce806d87007b377a2e`. [Package](https://www.npmjs.com/package/@validators-dao/solana-shreds-client/v/2.4.0) · [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/52756496945) · [Build and tests on four platforms](https://github.com/ValidatorsDAO/solana-stream/actions/runs/52753451219)

- `ShredsQuicNativeClient` is new. It subscribes to ERPC Shreds QUIC (`erpc-shreds-quic-v1`, TLS 1.3 over UDP port 443) with server-side address filters, reconnect backoff, idle timeouts and `close()`, and hands each matched transaction's raw wire bytes (`rawTx`) and static format/delivery tags to Node.js without extra intermediate heap allocations.
- `ShredsClient` now enables transparent `zstd` and `gzip` response decompression on Shredstream gRPC (`SubscribeEntries`) via `solana-stream-sdk` 6.3.0.

## Rust SDK 6.3.0 - 2026-12-30

Published from commit `9acad28a` using crates.io trusted publishing. The registry archive has SHA-256 `681af5ba401fae3d7f0e1a2936dde4b3205eb34d15b6404e497657751f33b0d1`. [Crate](https://crates.io/crates/solana-stream-sdk/6.3.0) · [GitHub Release](https://github.com/ValidatorsDAO/solana-stream/releases/tag/v6.3.0) · [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/52753456675)

- `ShredsQuicClient`, `ShredsQuicEndpointBuilder`, `ShredsQuicBuilder` and `ShredsQuicSubscription` are new. They connect to ERPC Shreds QUIC (`erpc-shreds-quic-v1`, TLS 1.3 over UDP port 443) and yield server-filtered Solana transactions (`Legacy`, `V0` and SIMD-0385 `V1`) across RFC 9221 QUIC Datagrams and unidirectional fallback streams with `O(1)` signature extraction (`signature_bs58()`) and `decode_transaction`.
- `ShredsFilter` and `ShredsTxFilter` provide unified server-side address filter builders (`account_include`, `account_exclude`, `account_required`, `signature`, `accounts.account`, and optional Geyser-compatible `vote`) shared across `ShredstreamClient::subscribe_with_filter` and `ShredsQuicClient::connect_with_filter`. `SubscribeRequestFilterTransactions` adds optional `vote` and `signature` fields (`..Default::default()` continues to initialize unspecified fields).
- `ShredstreamClient::connect` automatically negotiates `zstd` and `gzip` frame decompression on `SubscribeEntries`.
- `udp`: 32:32 erasure recovery now allocates two contiguous slabs (`38,496 B` data + `39,296 B` coding, `~78 KB` total) instead of 64 per-shred vectors (`68 -> 5–6` heap allocations per recovered FEC set).

## TypeScript SDK 4.4.0 - 2026-12-25

Published from commit `358279e7` using npm trusted publishing, with a provenance statement. The registry tarball has SHA-256 `a89b4946cdc2b87f970dfca93b5931c27ac725dd0e6dbd0ad36fa64b9891e789`. [Package](https://www.npmjs.com/package/@validators-dao/solana-stream-sdk/v/4.4.0) · [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/51769735911)

- `GeyserClient` reads through `GeyserConnection` of the native client 2.3.0, which hands over every update that has arrived at once. Methods, streams, updates, options and errors are those of the upstream client, and a test compares the two. One thing is better: when the server ends a stream, a slow reader still gets every update that arrived, where the upstream client drops up to 15. [Numbers](docs/performance.md#geyser-updates-to-your-handler).

## Native Shreds client 2.3.0 - 2026-12-25

Published from commit `e7565574` using npm trusted publishing, with a provenance statement. The registry tarball has SHA-256 `0b04fe90ff0cc73298d01fbe8ef843cb1446a25100ae1547dff38ab5f9730df7`. [Package](https://www.npmjs.com/package/@validators-dao/solana-shreds-client/v/2.3.0) · [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/51764595900) · [Build and tests on four platforms](https://github.com/ValidatorsDAO/solana-stream/actions/runs/51757295792)

- `GeyserConnection` is new. It reads Yellowstone gRPC streams in batches: one read takes every update that has arrived, where the official Node.js client crosses between Rust and JavaScript once for each. It takes the options of the official client and uses the same Rust client underneath. The Shreds functions are unchanged.

## Rust SDK 6.2.0 - 2026-12-25

Published from commit `e7565574` using crates.io trusted publishing. The registry archive has SHA-256 `23db3e93049f9e24d43e26bd644c9cacd39fb05060a9caa24b2dab0481e82ec6`. [Crate](https://crates.io/crates/solana-stream-sdk/6.2.0) · [GitHub Release](https://github.com/ValidatorsDAO/solana-stream/releases/tag/v6.2.0) · [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/51757299104)

- `udp`: the repair of missing shreds takes less than half the instructions of 6.1.0 on x86-64 with AVX2, SHA-256 aside, and two thirds without AVX2. It computes the missing shreds directly from the ones that arrived, with Lagrange's formula, where it inverted a matrix for each pattern of losses. The crate no longer depends on `reed-solomon-erasure`, which brought an old `lru` with an advisory. In time, a block whose shreds arrive out of order takes 2.1 ms instead of 2.9 ms on an x86-64 processor with AVX2 and SHA instructions. [Numbers](docs/performance.md#the-repair-itself).
- The public API is that of 6.1.0, and nothing in your code has to change.

## TypeScript SDK 4.3.0 - 2026-12-25

Published from commit `009e8eec` using npm trusted publishing, with a provenance statement. The registry tarball has SHA-256 `4635654b5717f067025ea436fdceada06375941801220b4ba27ad693c4ed93c5`. [Package](https://www.npmjs.com/package/@validators-dao/solana-stream-sdk/v/4.3.0) · [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/51755649858)

- `subscribeShreds` receives through `subscribeEntriesBinary` of the native client 2.2.0, so the bytes of an update no longer pass through a JSON text. Nothing changes for your code. [Numbers](docs/performance.md#shreds-native-callback).
- `decodeEntries` reads the right range of a `DataView` and of other views.

## TypeScript SDK 4.2.0 - 2026-12-25

Published from commit `f561ba3c` using npm trusted publishing, with a provenance statement. The registry tarball has SHA-256 `a1f815e1060d9fc528dd1761f18a20009a26b0b3805ca1589fb2786b6a211973`. [Package](https://www.npmjs.com/package/@validators-dao/solana-stream-sdk/v/4.2.0) · [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/51750922018)

- `decodeEntries` and its types (`DecodedEntry`, `DecodedTransaction`, `DecodedMessage`, …) are new. It returns legacy, v0 and v1 transactions in one shape, and `programIdIndex` and `accounts` index `accountKeys` directly. In the output of `decodeSolanaEntries`, the lists of a legacy or v0 message start with their encoded length, so the same index reads the account before the right one. That function is unchanged. `decodeEntries` reads the bytes in JavaScript and does not go through the JSON of the native decoder; on every input of our tests, whole or damaged, the two agree.
- `subscribeShreds` with types is new: `onStatus` learns when the stream connects, why it ended and when the next attempt starts, `reconnect` subscribes again, and `close()` ends the subscription. It needs the native Shreds client 2.1.0, which 4.2.0 installs. `ShredsClient` keeps its types and arguments; a stream that ends now also writes a line to stderr. `@triton-one/yellowstone-grpc` moves to 10.1.0.
- `GeyserClient` has its types in a project with `module: nodenext` (or `node16`). TypeScript found no constructor there with 4.0.0, and no methods with 4.1.0. What runs did not change. You can remove a workaround such as `// @ts-expect-error`, which now reports that there is no error. A fake client in a test, such as `{ subscribe: async () => null }`, needs a cast there now, as it already did with a bundler.

## Rust SDK 6.1.0 - 2026-12-25

Published from commit `f8a5a6da` using crates.io trusted publishing. The registry archive has SHA-256 `aed73f214b8846d1d08dc5148c74d471638558933f3390724386a7c4b32414d5`. [Crate](https://crates.io/crates/solana-stream-sdk/6.1.0) · [GitHub Release](https://github.com/ValidatorsDAO/solana-stream/releases/tag/v6.1.0) · [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/51743000237)

- `udp`: the repair of missing shreds multiplies with the SIMD instructions of the processor, AVX2 or NEON. With AVX2 it takes about a quarter of the instructions it took, SHA-256 aside. The processor is asked when the program runs, so a binary still runs where AVX2 is missing, as fast as before. Shreds that arrive out of order are repaired too, so this is not only about loss. [Numbers](docs/performance.md#the-repair-itself). A build that also contains `solana-ledger` had SIMD before, from a feature that crate turns on. There the repair takes a little longer on x86-64, and a little less on ARM64 (#179, #183).
- The public API is that of 6.0.0, and nothing in your code has to change. Inside, the source is now split into files of at most 400 lines, one job each. Log lines of the receiver have a longer target for it, such as `solana_stream_sdk::shreds_udp::run`: a filter on `solana_stream_sdk::shreds_udp` still matches, unless it compares the whole name.
- docs.rs shows the modules behind the `udp` feature, `shreds_udp` and `shred`.

## Native Shreds client 2.2.0 - 2026-12-25

Published from commit `d06e3c9f` using npm trusted publishing, with a provenance statement. The registry tarball has SHA-256 `1560ddcfc9627aa28ceb851048b5b931218d2d25f4eb6c428c0f652973f5d3ba`. [Package](https://www.npmjs.com/package/@validators-dao/solana-shreds-client/v/2.2.0) · [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/51737859364) · [Build and tests on four platforms](https://github.com/ValidatorsDAO/solana-stream/actions/runs/51735284938)

- `subscribeEntriesBinary` is new: like `subscribeEntries`, but the callback gets `{ slot, entries }` with the bytes in a `Uint8Array`, and nothing goes through JSON. `subscribeEntries` is unchanged.
- This package and the source of the entry decoder are built with napi 3 and `@napi-rs/cli` 3. The functions, their types and what they return are the same. On a system without a binary (Alpine, Windows), the error keeps its code `MODULE_NOT_FOUND` and now names the systems that work. The Linux release binaries of the Shreds client are both built in the manylinux2014 containers.

## Rust SDK 6.0.0 - 2026-12-24

Published from commit `4dc738fe` using crates.io trusted publishing. The registry archive has SHA-256 `9a7b1ca910e71ec4a3eaf76e8cd47f666890b5c8c1c405618ab869ee796d47a0`. [Crate](https://crates.io/crates/solana-stream-sdk/6.0.0) · [GitHub Release](https://github.com/ValidatorsDAO/solana-stream/releases/tag/v6.0.0) · [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/51622796447)

- **Breaking: Agave 4.5.2 crates, and Rust 1.99.1 or later.** `solana-entry` and `solana-rpc-client` move to 4.5.2, `solana-message` and `solana-transaction` to 6, `solana-hash` to 4.7 and `wincode` to 0.6.3. The SDK's own functions and types are unchanged. Code that names Solana types must move to the same majors, block ids inside block markers are `BlockId` instead of `Hash`, and `sanitize()` on a v1 message no longer applies the bank's limits. [Migration guide](docs/migration-v6.md).
- The shred decoder is compared with `solana-ledger` 4.5.2. Leaders on Agave 4.5 no longer leave room for a retransmitter's signature at the end of a slot; the SDK still reads the shreds of older leaders that do.
- The test dependencies no longer contain `ed25519-dalek` 1.0.1, `curve25519-dalek` 3.2.0 and `rand` 0.7.3, which Agave 4.4 brought in. The exceptions for their advisories are gone from `deny.toml`. The published crate never built them since 5.0.

## Native Shreds client 2.1.0 - 2026-12-24

Published from commit `332a7634` using npm trusted publishing, with a provenance statement. The registry tarball has SHA-256 `0d6befc43d6f919421b5b30678272ea1fabeb4ea4f85de8c9dde72f7bfd95c09`. [Package](https://www.npmjs.com/package/@validators-dao/solana-shreds-client/v/2.1.0) · [Four-platform build](https://github.com/ValidatorsDAO/solana-stream/actions/runs/51594177506) · [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/51608824415)

- `subscribeEntries` takes a status callback and options after the entries callback, and returns an object with `close()`. The status callback learns when the stream connects, why it ended or could not be opened, and when the next subscription starts. `reconnect` subscribes again, and `idleTimeoutMs` ends a stream that fell silent. Before, a stream that the server closed ended without a word, and an error only reached stderr. Calls with two arguments work as before, and now also write the end of a stream to stderr.

## TypeScript SDK 4.1.0 - 2026-12-24

Published from commit `ed45e8ba` using npm trusted publishing, with a provenance statement. The registry tarball has SHA-256 `6f2d2701f549068976c9f7985eb2c1ceece7af60ec2e9dfb61165be48096f5d6`. [Package](https://www.npmjs.com/package/@validators-dao/solana-stream-sdk/v/4.1.0) · [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/51583147674)

- The SDK loads on macOS 27. 4.0.0 depends on `@validators-dao/solana-shreds-client` 2.0.0, whose macOS binaries macOS 27 refuses (`mis-aligned LINKEDIT string pool`), so `import '@validators-dao/solana-stream-sdk'` failed. 4.1.0 depends on 2.0.1. CI and the release workflow install the packed SDK in an empty project and check this.
- `GeyserClient` is a subclass of the Yellowstone `Client` that opens 16 MiB HTTP/2 stream and connection receive windows with adaptive windows off, where it was the upstream `Client` itself. The constructor takes the same arguments, and channel options you pass win. New exports `geyserChannelOptions`, `DEFAULT_GEYSER_CHANNEL_OPTIONS` and `HIGH_THROUGHPUT_GRPC_WINDOW_BYTES` (#133).

## Rust SDK 5.2.1 - 2026-12-02

Published from commit `5095876d` using crates.io trusted publishing. The registry archive has SHA-256 `9991643e77251c62187bbbd0100aed74d9bdfae824a3ed3af211136d9072db87`. [Crate](https://crates.io/crates/solana-stream-sdk/5.2.1) · [GitHub Release](https://github.com/ValidatorsDAO/solana-stream/releases/tag/v5.2.1) · [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/46906207149)

- The Rust workspace and native entry decoder source now use the Agave 4.4.2 stable patch. The SDK's differential tests compare against the matching 4.4.2 ledger. Rust SDK 5.2.0 was published with 4.4.1. The standalone Rust starters now require SDK 5.2.1. The Geyser and Shreds gRPC starters align their direct RPC client pin with Agave 4.4.2. [Wire compatibility and upstream changes](docs/transaction-v1.md#yellowstone-wire-compatibility).
- Require h2 0.4.21 (sensitive header indexing and flow-control fixes), rustls 0.23.47 (TLS/QUIC protocol fixes), prost 0.14.6 (wire-type checks for map fields) and, for the UDP feature, bytes 1.12.2 (buffer ordering and integer decoding fixes). Updating the SDK in an existing application lockfile enforces the HTTP/2, TLS and protobuf floors in both the default and UDP builds. The bytes minimum applies when UDP is enabled.
- Refresh the locked TLS certificate verifier and root lists. Update the optional RocksDB zlib backend lock to libz-sys 1.1.33 for RUSTSEC-2026-0544. [Security scope and remaining advisories](SECURITY.md).

## Rust SDK 5.2.0 - 2026-12-02

Published from commit `a10ee8ee` using crates.io trusted publishing. The registry archive has SHA-256 `06cfeb3082b5604c13686bead74f7133200bbead063b96a31dad7060657c6565`. [Crate](https://crates.io/crates/solana-stream-sdk/5.2.0) · [GitHub Release](https://github.com/ValidatorsDAO/solana-stream/releases/tag/v5.2.0) · [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/46896119748)

The `slv bot init` UDP starter requires SDK 5.2.0. Both binaries read the selected recovery mode on startup, drain newly ready segments and clean up all FEC sets in each completed component.

- Rust UDP receivers can choose `data-only` for first-observation workloads or keep `recover` for coverage. Both workspace UDP binaries and the high-level runner accept `SHREDS_UDP_RECOVERY_MODE`. See [the configuration guide](docs/udp-shreds.md#choose-a-recovery-mode).
- In a same-host UDP test with a repair immediately before a healthy transaction, time to decode the following transaction was 17.4 µs p99 in `data-only` mode and 495.3 µs in `recover` mode. Both modes delivered the following transaction in all 2,048 trials. [Conditions and coverage trade-offs](docs/performance.md#what-a-recovery-costs-the-following-transaction).

## Native Shreds client 2.0.1 - 2026-12-02

Published [`@validators-dao/solana-shreds-client` 2.0.1 on npm](https://www.npmjs.com/package/@validators-dao/solana-shreds-client/v/2.0.1). The registry tarball matches the four-platform artifact produced from commit `6adc2cd5a3d1f189cb57afb9512de5ef00193817`. The [native package workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/46853270558) exercised the packed callback on macOS and Linux, each on x64 and ARM64.

The client serializes a borrowed byte slice directly to the existing JSON callback. Same-host throughput rose from 6,965 to 23,975 messages/s for 8 KiB messages with 32 outstanding. Time from server write to callback entry at p99 fell from 4.659 to 1.513 ms. [Measurement conditions](docs/performance.md#shreds-native-callback).

## Rust SDK 5.1.0 - 2026-12-02

Published from commit `6adc2cd5` using crates.io trusted publishing. The registry archive has SHA-256 `52d0c84c9d27a0127b2735f814770a218f31dac8a935bac4ee6472a012ca33dd`. [Crate](https://crates.io/crates/solana-stream-sdk/5.1.0) · [Release workflow](https://github.com/ValidatorsDAO/solana-stream/actions/runs/46858714527)

- Rust `solana-stream-sdk` adds fixed 32:32 erasure recovery, effective-slot shred validation policies and a way to drain ready segments after reordered arrivals. Existing observation mode still exposes complete data before coding parity is available. See [UDP activation, recovery and authentication](docs/udp-shreds.md).
- Verified signed Transaction v1 decoding across Rust, Node and the stream representations at 64, 65, 96 and 97 accounts. The Agave version and SIMD-0596 gate determine execution validity. See [the compatibility matrix and upstream client limits](docs/transaction-v1.md).
- The optional UDP block-time monitor samples the first accepted data shred per slot and bounds its RPC backlog. The reported average now describes a bounded sample of slots.
- Corrected the Token-2022 ID in the Rust default mint watcher. The built-in Pump.fun finder and detailer compare binary System Program keys, avoiding Base58 formatting for each candidate mint.
- The default Rust SDK omits its direct chrono dependency. [Supported build and advisory scope](SECURITY.md).

## 5.0.0 - 2026-11-13 — the `udp` feature without `solana-ledger`

Published 2026-11-13: crates.io `solana-stream-sdk` 5.0.0, from `main` de658bb by `.github/workflows/release.yml` with crates.io trusted publishing (run 43461974320). Rust only: no npm package was published. Migration: [docs/migration-v5.md](docs/migration-v5.md).

### Rust SDK 5.0.0: the `udp` feature without `solana-ledger` (breaking)

- The SDK decodes shreds itself: `solana_stream_sdk::shred` (behind `udp`) replaces `solana-ledger` in the UDP receiver. It decodes the Merkle shreds Agave 4.4.1 sends (chained, resigned or not; Agave 4.4.1 no longer accepts legacy or unchained shreds, and neither does the SDK), makes the checks Agave's `sanitize` makes in the same order with the same error messages (except `TruncatedHeaders`, where Agave reports its header deserializer's error, and `InvalidErasureShardIndex`, where Agave prints the headers), computes the Merkle root from a shred and its proof, checks the leader's signature, and deshreds. Each piece names the `solana-ledger` 4.4.1 function it follows.
- `udp` no longer builds `solana-ledger`, and with it RocksDB, OpenSSL, `native-tls`, `hyper-tls` and bzip2 (`libbz2-rs-sys`, licence `bzip2-1.0.6`). It needs no `[patch.crates-io]` and no libclang. It resolves 419 crates instead of 648 (`cargo tree -p solana-stream-sdk --features udp -e normal`). It keeps `solana-rpc-client`, for block times only (the SDK fetches no leader schedule), whose `reqwest` uses rustls. `scripts/check-udp-deps.sh` (run in CI on `cargo tree --target all`, with a self-test in `scripts/tests/`) fails if the feature builds any of these, `bindgen`, `solana-runtime`, `solana-storage-bigtable`, `agave-precompiles`, or `ed25519-dalek` < 2.0.0 / `curve25519-dalek` < 4.1.3. CI also runs `cargo test -p solana-stream-sdk --features udp` on its own.
- Breaking: `deshred_shreds_to_entries`, `deshred_shreds_to_component`, `ShredReadyBatch::shreds`, `DecodedShred::shred` and the receiver's batches use `solana_stream_sdk::shred::Shred` instead of `solana_ledger::shred::Shred`. The function names and what they do are unchanged. `Shred` keeps Agave's variants (`ShredCode`, `ShredData`) and the accessors the receiver and its clients use. Code written against `solana_ledger::shred` needs more than the import where it uses what differs: `proof_size()` returns `u8`, `payload()` returns the SDK's read-only `shred::Payload`, `layout::get_shred` takes `&[u8]` and `layout::get_flags` returns `u8`; `Shred::id`, `into_payload`, `has_correct_proof_size`, `is_shred_duplicate`, `retransmitter_signature_offset`, `ShredFlags`, `ShredId` and the layout functions that write or take packets (`get_shred_id`, `get_shred_and_repair_nonce`, `get_common_header_bytes`, `get_shred_mut`, `set_retransmitter_signature`, `resign_shred`, `resign_packet`) are absent. [docs/migration-v5.md](docs/migration-v5.md) lists each with its replacement.
- New API in `solana_stream_sdk::shred`: `Shred::new_from_serialized_shred`, `sanitize`, `merkle_root`, `chained_merkle_root`, `retransmitter_signature`, `verify(&leader)`; `deshred` (Agave's `Shredder::deshred`); `ShredError`; `wire` (also `layout`): `get_slot`, `get_index`, `get_fec_set_index`, `get_signature`, `get_merkle_root`, … and `verify_shred(packet, &leader)`, the check Agave's `sigverify_shreds::verify_shred_cpu` makes on a received packet.
- Tests: `tests/shred_differential.rs` runs the SDK and `solana-ledger` 4.4.1 on the same bytes and requires the same answer (every field, every public reader, `sanitize`, the Merkle roots, the leader signature on the decoded shred and through Agave's `verify_shred_cpu`, `deshred`), on 14,912 shreds from Agave's `Shredder`, 36,580 corrupted copies, 88,600 header values at the limits `sanitize` checks, 2,100 coding shreds whose erasure batch ends at or near the slot limit, 6,848 shreds with every proof size, all 256 variant bytes, 18,336 deshred lists and 30,000 random inputs; and 1,024 shreds carrying a genuine signature of the same leader from another erasure batch (including the batch whose root they chain to) must be rejected by both. Keys and inputs are seeded, so the counts repeat. `solana-ledger` is a dev-dependency only (these tests, and the `Shredder` fixtures of the older UDP tests); the workspace keeps the `rust-rocksdb` `[patch.crates-io]` for it, and `cargo test` in this repository still needs libclang.
- The UDP receiver does not check leader signatures (it did not in 4.x either), and `run_shreds_udp` has no hook for it. `shred::wire::verify_shred` does it, with the slot's leader from a leader schedule you trust, in a receive loop of your own (`recv_raw`, `verify_shred`, `decode_udp_datagram`, `insert_shred`); see the migration guide.

Moving from 4.x (only if you enable `udp`):

1. `solana-stream-sdk = { version = "5.0.0", features = ["udp"] }`. Remove the `librocksdb-sys` and `rocksdb` lines under `[patch.crates-io]`, and `solana-ledger`, unless something else in your workspace needs them (tests that make shreds with `Shredder` keep it as a dev-dependency, with the patch).
2. Replace `solana_ledger::shred::{Shred, layout}` with `solana_stream_sdk::shred::{Shred, layout}`; `shred::Error` is `shred::ShredError`, `Shredder::deshred(…)` is `shred::deshred(…)`. Checking a received packet's signature: `shred::wire::verify_shred(&packet, &leader)` with the leader of `wire::get_slot(&packet)`. Then adapt the calls that differ, listed in [docs/migration-v5.md](docs/migration-v5.md).
3. `client/shreds-udp-rs` needs no source change, and a crate like the `temp-release/shreds-udp-rs` starter needs only `Cargo.toml` changes: SDK 5.0.0, no `solana-ledger`, no `[patch.crates-io]`.

### High-throughput gRPC defaults (#133)

- `ShredstreamClient::connect` opens 16 MiB HTTP/2 stream and connection receive windows, with adaptive windows off, instead of tonic's defaults: a small window caps a stream at about window / round-trip time.
- New module `transport`, re-exported at the crate root: `tune_grpc_endpoint` (a tonic `Endpoint`) and `tune_geyser_grpc_builder` (a Yellowstone `GeyserGrpcBuilder`) apply the same windows, and builder calls after them override them; `HIGH_THROUGHPUT_GRPC_WINDOW_BYTES` (16 MiB). The re-exported `GeyserGrpcClient` keeps its upstream defaults. `client/geyser-rs`, `client/geyser-ts`, the `geyser_reconnect` example and the `geyser-rs`/`geyser-ts` starters open the same windows.

### Other changes

- `package/solana-shreds-client` (the source of the npm native client, which does not use `udp`) requires the SDK at 5.0.0 so that it keeps building against this repository's crate. The workspace optimizes `solana-ed25519` and `sha2` in its dev builds: the shred tests check hundreds of thousands of signatures, which take 5 ms each unoptimized.
- `shreds_udp::TransactionsBySlot` names the map type (`Arc<DashMap<u64, Vec<(String, DateTime<Utc>)>>>`) inside the `Option` that `ShredsUdpState::transactions_by_slot` returns; no type changes.
- Starters (`temp-release/`, which `slv bot init` copies from `main`) move to the published 4.0.0:
  - `geyser-rs` and `geyser-ts` are now the same code as `client/geyser-rs` and `client/geyser-ts`: the reconnecting subscription with `Disconnected` handling, redacted logs, the plaintext-token warning, and the faster TypeScript queue.
  - `shreds-rs`, `shreds-ts` and `shreds-udp-rs` move to SDK 4.0. `shreds-udp-rs` enables the `udp` feature and carries the rust-rocksdb `[patch.crates-io]` lines it needs.
  - The Rust starters declare `rust-version = "1.98.1"`.
- `trade-app` builds again. `ultima-swap-pumpfun` is pinned to `dbbe5f6e` (later commits add a required field to `SellParams` / `BuyParams`, so `cargo build` failed). It moves to SDK 4.0 and `dotenvy`, and keeps its own runner: it trades at processed commitment without de-duplication, and the 4.0 runner replays from the last confirmed slot after each reconnect, which would resend recent pool creations.
- TypeScript starters are standalone pnpm projects, as users get them. Each has a `pnpm-workspace.yaml` that decides esbuild's install script: without one, pnpm 11 stops `pnpm install` with `ERR_PNPM_IGNORED_BUILDS`. They are no longer packages of the repository's workspace.
- CI installs, type-checks, tests and builds the TypeScript starters on their own, and runs `cargo check --all-targets` on the four Rust starters against the published SDK.
- Docs: `client/shreds-rs`'s README moved from SDK 3.0.0 and Rust 1.96.1 to SDK 4.0 and Rust 1.98.1; the crate README from Rust 1.96.1 to 1.98.1, and its examples name SDK 5.0.0.

## 4.0.0 - 2026-11-06 — Yellowstone gRPC 17 clients, Agave 4.4

Published 2026-11-06: crates.io `solana-stream-sdk` 4.0.0; npm `@validators-dao/solana-stream-sdk` 4.0.0 (published from a workstation, so without a provenance statement; later releases go through `.github/workflows/release.yml`). `@validators-dao/solana-shreds-client` 2.0.0 and `@validators-dao/solana-entry-decoder` 2.5.0 are unchanged and not republished. Migration: [docs/migration-v4.md](docs/migration-v4.md).

- Rust: `yellowstone-grpc-client` 15.0.0 → 17.0.0 (`yellowstone-grpc-proto` stays 14.0.1). `subscribe_with_reconnect` yields `ReconnectEvent::Update(update)` and `ReconnectEvent::Disconnected { partial_banks, replay_from_slot }` at any commitment; re-exported as `GeyserReconnectEvent`, `GeyserDisconnected`, `GeyserBankRef`, `GeyserReconnectConfig`, `GeyserReconnectPolicy`, `GeyserBackoff`, `GeyserReconnectStream` and `GEYSER_RECONNECT_FILTER_KEY`. New example `geyser_reconnect`.
- Rust: Solana crates 4.2.2 → 4.4.1 (`solana-entry`, `solana-ledger`, `solana-rpc-client`), `solana-message` / `solana-transaction` 5.x, `wincode` 0.6, `http` 1.x in `SolanaStreamError::InvalidUri`. MSRV 1.98.1; the repository toolchain is Rust 1.99.1.
- Rust: the `udp` feature is opt-in. It needs Agave's `rust-rocksdb` patch in the workspace that enables it (`solana-ledger` 4.4.1 does not build against crates.io `rocksdb`). Without it the SDK resolves 396 crates instead of 684.
- Node.js: `@triton-one/yellowstone-grpc` 9.0.0 → 10.0.0 (napi 0.4.0). `subscribeWithReconnect()` yields `Update` and `Disconnected { partialBanks, replayFromSlot }` events; reconnect options take `policy` and `slotsBehind`. New exports: `ClientReconnectDuplexStream`, `RECONNECT_FILTER_KEY` and the `BankRef`, `ChannelOptions`, `ReconnectEvent`, `ReconnectOptions`, `SubscribeRequest`, `SubscribeUpdate` types. `engines.node` is `>=22`; CI runs Node.js 22, 24 and 26.
- Sample clients `client/geyser-rs` and `client/geyser-ts` stream with the reconnecting subscription and hand `Disconnected` to user code (never dropped by the bounded queue); they subscribe again with `from_slot` when the stream gives up, and stop on `RESOURCE_EXHAUSTED`. `client/geyser-rs` no longer uses the unmaintained `backoff` crate.
- Native packages: the sources of `@validators-dao/solana-entry-decoder` (now on `solana-entry` 4.4.1) and `@validators-dao/solana-shreds-client` (now on SDK 4.0) moved; their published binaries (2.5.0, 2.0.0) are unchanged and need a rebuild for a new release.
- `temp-release/` (served by `slv bot init`) still uses 3.x; moving it to 4.0 is the next step.
- macOS: the `client/geyser-rs` README no longer recommends `DYLD_LIBRARY_PATH=/opt/homebrew/opt/llvm/lib`, which makes Rust 1.99 fail with `LLVM version mismatch`.

### Performance (measured)

- UDP shreds: `insert_shred` pruned the `completed` and `suppressed` TTL maps on every datagram, reading the clock once per entry; `completed` keeps every FEC set finished in the last 30 s. The maps are now pruned at most every 250 ms, and a lookup checks the entry's own age, so TTLs are unchanged. Pipeline bench (`bench_udp_pipeline`: 300 slots of 20 FEC sets, 403,200 datagrams, decode → insert → deshred, median of 5 runs): 94,236 → 855–881 ns per datagram (11k → ~1.15M datagrams/s), same output.
- TypeScript runner: the consumer takes queued events synchronously instead of awaiting `next()` per event, and yields to the event loop every 1024 events. `bench/queue.bench.ts` (2M events, Node 24): 5.7–7.4 → 24.8–29.4 M events/s.
- Measured without a code change: reconnect resume time after a dropped connection (`bench_reconnect_gap`) is a median 103 ms with the 4.0 runner against 552 ms with the 3.0 runner. Requesting zstd/gzip responses from `grpc-ams1.erpc.global` changes nothing on the wire (the server sends uncompressed); `examples/geyser_wire_bench.rs` measures that the template's filter would shrink by 60% with per-message zstd.

### Security

- Credentials stay out of logs: `solana_stream_sdk::redact` (`redact_url`, `redact_urls`) strips credentials, path and query from URLs. `ShredsUdpConfig::describe()` logged `rpc=<endpoint>` as it was and the UDP block-time lookup logged RPC errors with the request URL, both including any `?api-key=`; they now log the redacted form. The sample clients log the endpoint and RPC errors the same way (`src/utils/redact.ts` in the TypeScript clients) and warn when `X_TOKEN` would go unencrypted over `http://` to another host.
- CI: gitleaks over the whole history and the tracked-file hygiene gate from elsoul/erpc-sdk (`scripts/run-gitleaks.sh`, `scripts/check-oss-hygiene.sh`, with a self-test), `cargo deny check` (`deny.toml`: advisories, licenses, bans, and sources limited to crates.io plus Agave's rust-rocksdb fork) and `pnpm audit`.
- Dependencies: RustSec vulnerabilities in `Cargo.lock` 25 → 2 (with the 4.0 update), and the remaining two (`ed25519-dalek` 1.0.1, `curve25519-dalek` 3.2.0) come only through Agave's `agave-precompiles` in the opt-in `udp` build; `deny.toml` records why each accepted advisory is accepted. `dotenv` (unmaintained) → `dotenvy`. `pnpm audit` 16 → 0: `tsup` 8.5.1 → 9.0.0, `npm-run-all` (unmaintained) → `npm-run-all2`.
- Release: `.github/workflows/release.yml` publishes with OIDC trusted publishing (no stored registry token) and npm provenance; manual dispatch, dry run by default. `@validators-dao/solana-stream-sdk` sets `publishConfig.provenance`.
- `SECURITY.md` and `CONTRIBUTING.md`.
- Removed `temp-release/geyser-ts3.tar.gz`, `shreds-rs3.tar.gz` and `shreds-ts.tar.gz`: no longer served (`slv` ≥ 0.13.14 copies `temp-release/<dir>/`; the old download location returns 404) and they still named Shreds and gRPC hosts that do not resolve.

### Yellowstone gRPC 17 readiness and templates

- Yellowstone gRPC 17 (Agave 4.4): document what changes for clients — `from_slot` replays only from the first request of a stream, commitment statuses and `CreatedBank` follow the content at confirmed/finalized, and an oversized request ends the stream with `RESOURCE_EXHAUSTED` ([docs/alpenglow.md](docs/alpenglow.md#yellowstone-grpc-17-agave-44)). No SDK package changes: `geyser.proto` is unchanged.
- Geyser sample runners (`client/geyser-rs`, `client/geyser-ts` and their `temp-release/` copies, including `trade-app`): stop with the server's message when the server ends the stream with `RESOURCE_EXHAUSTED`, instead of reconnecting forever (Rust) or up to `maxRetries` (TypeScript). The binaries exit with status 1.
- Templates and docs: replace the Shreds and Geyser gRPC hosts that no longer resolve (`shreds-ams`, `shreds-ams-9`, `grpc-ams`, `grpc`) with `http://shreds-ams6-1.erpc.global` and `http://grpc-ams1.erpc.global`. `scripts/check-erpc-endpoints.mjs` fails CI on a host that is not in service.
- Add CI (GitHub Actions): endpoint check, TypeScript SDK and Geyser template tests, Rust workspace tests.

## 3.0.0 - 2026-10-21 — Alpenglow

Published 2026-10-21: crates.io `solana-stream-sdk` 3.0.0; npm `@validators-dao/solana-stream-sdk` 3.0.0. `@validators-dao/solana-shreds-client` 2.0.0 and `@validators-dao/solana-entry-decoder` 2.5.0 are unchanged. Migration: [docs/alpenglow.md](docs/alpenglow.md).

- Rust SDK 3.0.0 adds the block-marker API for Alpenglow: `classify_block_marker`, `decode_block_component`, `BlockComponentPayload`, `BlockMarkerKind` and `deshred_shreds_to_component`. `BlockMarkerKind` is `#[non_exhaustive]`, so a `match` on it needs a wildcard arm. `deshred_shreds_to_entries` keeps its signature and returns an empty `Vec` for a marker payload.
- Rust: re-export the `solana-entry` crate as `solana_stream_sdk::solana_entry`, so the marker types inside `BlockComponentPayload` need no extra dependency.
- The UDP runner (`run_shreds_udp`) counts markers by kind (`ShredMetrics::block_marker_count`), logs an `UpdateParent` marker with its new parent slot and keeps marker payloads out of the entry path. The sample UDP clients (`shreds-udp-rs`, `generic_logger`) log the marker kind.
- Update the Rust Yellowstone dependencies to client 15.0.0/protobuf 14.0.1 and re-export `GeyserSubscribeRequestFilterBlockFooter`, `GeyserUpdateBlockFooter`, `GeyserUpdateEntryUpdateParent` and `GeyserSubscribeUpdateDeshredUpdateParent`. The new protobuf fields and `UpdateOneof` variants are breaking for struct literals and exhaustive matches (see the [migration guide](docs/alpenglow.md)).
- Rust: `subscribe` and `subscribe_with_request` of `yellowstone-grpc-client` no longer reconnect, even when `GeyserGrpcBuilder::set_reconnect_config` is set (in 13.5.0 that setting made them reconnect). The setting still compiles but the stream ends at the first disconnect. Use `subscribe_with_reconnect` (processed commitment, no `from_slot`; handle `ReconnectEvent::DiscardBanks`) or write your own reconnect loop.
- Node.js: calling `SubscribeRequest.encode` directly with a request that has no `blockFooter` throws; `stream.write` fills the missing field first and is not affected.
- Node.js SDK 3.0.0 moves to `@triton-one/yellowstone-grpc` 9.0.0 and exports `SubscribeRequestFilterBlockFooter`.
- Node.js: add `classifyBlockMarker(payload)` and the `BlockMarkerKind` type, so `entries` bytes can be checked for an Alpenglow block marker before `decodeSolanaEntries` (which decodes a marker as an empty list).
- Rust and Node.js: a block marker followed by zero padding after its declared length is classified (and, in Rust, decoded) as its kind.
- Unchanged: the Solana crates stay at 4.2.2 (`solana-entry` 4.2.2 already contains `block_component`) and Rust stays at 1.96.1. `@validators-dao/solana-entry-decoder` 2.5.0 and `@validators-dao/solana-shreds-client` 2.0.0 are not republished.

## 2.0.0 - 2026-09-17 — Transaction v1

Published 2026-09-17: crates.io `solana-stream-sdk` 2.0.0; npm `@validators-dao/solana-stream-sdk` 2.0.0, `@validators-dao/solana-shreds-client` 2.0.0, `@validators-dao/solana-entry-decoder` 2.5.0 (native decoders rebuilt for darwin/linux × x64/arm64). Migration: [docs/transaction-v1.md](docs/transaction-v1.md).

- Rust SDK 2.0.0, Node.js SDK/client 2.0.0 and entry decoder 2.5.0 (see the [migration guide](docs/transaction-v1.md)).
- Decode legacy, v0 and v1 entries with the Agave 4.2.2 wire schema in Rust, UDP reconstruction and the native Node.js decoder. Use `solana_stream_sdk::decode_entries` instead of a legacy `bincode` decoder.
- Move Rust public transaction types to the compatible modular Solana crates and require Rust 1.96.1. The optional `udp` feature remains enabled by default.
- Update Yellowstone dependencies to Rust client 13.5/protobuf 12.7 and Node.js client 7.0.1, preserving v1 configuration presence and values.
- Return a present Node.js v1 `config.priorityFee` as an exact decimal string, including zero, preserving values above JavaScript's safe integer limit.
- Keep the existing Shredstream gRPC method and field numbers, provider-independent endpoint selection and local protobuf definitions.

## 1.4.0 - 2026-06-26

- Updated the Rust Yellowstone client to `yellowstone-grpc-client@13.1.1` and protobuf crate to `yellowstone-grpc-proto@12.5.0`, matching the current stable upstream 13.x client line.
- Removed legacy `yellowstone_grpc_proto::plugin` re-export aliases because upstream 12.5.0 no longer ships the `plugin` module.
- Added public aliases for Yellowstone 13.x deshred subscription types, token-account expansion controls, and cuckoo compressed account filter helpers.
- Updated Rust Geyser sample builders for new optional protobuf fields: `token_accounts`, `cuckoo_accounts_filter`, and `cuckoo_account_include`.
- Confirmed the TypeScript SDK remains on current upstream `@triton-one/yellowstone-grpc@5.0.9`.

## 1.3.0 - 2026-06-26

- Updated the TypeScript SDK and starter clients to Solana Kit (`@solana/kit`) for RPC block-time lookups.
- Updated the TypeScript Yellowstone client dependency to `@triton-one/yellowstone-grpc@5.0.9`.
- Updated the TypeScript build toolchain to pnpm 11, TypeScript 6, tsup 8.5, and Node 24 typings.
- Updated Rust lockfile dependencies within the current Agave 3.x compatible line and moved the workspace toolchain to Rust 1.89.
- Reduced known RustSec findings versus the previous lockfile without adding new advisories; remaining findings are inherited from Agave/Solana transitive dependencies.
- Documented the Yellowstone status: Agave 4.0.2 server/plugin support is available upstream in `rpcpool/yellowstone-grpc` `v13.3.0+solana.4.0.2`, while this SDK keeps the Rust Yellowstone public API on 10.x until a breaking 13.x migration removes or replaces the legacy `plugin` re-exports.

## 1.2.2 - 2026-06-25

- Fixed Direct Shreds UDP merge test coverage to match the create-first detail backfill behavior.
- Published `@validators-dao/solana-stream-sdk@1.2.2` to npm to align with the already published Rust crate.
