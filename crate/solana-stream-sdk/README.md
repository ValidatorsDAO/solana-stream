> Alpenglow has been active on Solana mainnet-beta since epoch 1064 (2026-10-21). It adds block markers to entry streams and changes the Yellowstone protocol. SDK 3.0.0 supports it — see the [Alpenglow migration guide](https://github.com/ValidatorsDAO/solana-stream/blob/main/docs/alpenglow.md).
> **4.0** moves to the Yellowstone gRPC 17 clients and the Agave 4.4 crates, and makes the reconnecting subscription (`subscribe_with_reconnect` / `subscribeWithReconnect`) the recommended way to stream Geyser updates. See the [4.0 migration guide](https://github.com/ValidatorsDAO/solana-stream/blob/main/docs/migration-v4.md).
> **5.0** decodes UDP shreds itself: the `udp` feature no longer builds `solana-ledger`, RocksDB, OpenSSL or bzip2, and needs no `[patch]`. Its shred type is now `solana_stream_sdk::shred::Shred`; see the [CHANGELOG](https://github.com/ValidatorsDAO/solana-stream/blob/main/CHANGELOG.md).
> **6.0** moves to the Agave 4.5.2 crates (`solana-transaction` and `solana-message` 6) and needs Rust 1.99.1. See the [6.0 migration guide](https://github.com/ValidatorsDAO/solana-stream/blob/main/docs/migration-v6.md).

> Transaction v1 is live on Solana mainnet (since epoch 1035, 2026-09-15). SDK 2.0.0 and later / entry decoder 2.5.0 decode it — see the [migration guide](https://github.com/ValidatorsDAO/solana-stream/blob/main/docs/transaction-v1.md).

<p align="center">
  <a href="https://slv.dev/" target="_blank">
    <img src="https://storage.validators.solutions/SolanaStreamSDK.jpg" alt="SolanaStreamSDK" />
  </a>
  <a href="https://twitter.com/intent/follow?screen_name=ValidatorsDAO" target="_blank">
    <img src="https://img.shields.io/twitter/follow/ValidatorsDAO.svg?label=Follow%20@ValidatorsDAO" alt="Follow @ValidatorsDAO" />
  </a>
  <a href="https://crates.io/crates/solana-stream-sdk">
    <img alt="Crate" src="https://img.shields.io/crates/v/solana-stream-sdk?label=solana-stream-sdk&color=fc8d62&logo=rust">
  </a>
  <a href="https://crates.io/crates/solana-stream-sdk">
    <img alt="Downloads" src="https://img.shields.io/crates/d/solana-stream-sdk?color=66c2a5">
  </a>
  <a aria-label="License" href="https://github.com/ValidatorsDAO/solana-stream/blob/main/LICENSE.txt">
    <img alt="" src="https://badgen.net/badge/license/Apache/blue">
  </a>
  <a aria-label="Code of Conduct" href="https://github.com/ValidatorsDAO/solana-stream/blob/main/CODE_OF_CONDUCT.md">
    <img alt="" src="https://img.shields.io/badge/Contributor%20Covenant-2.1-4baaaa.svg">
  </a>
</p>

# Solana Stream SDK

A Rust SDK for streaming Solana Data by Validators DAO.
This SDK provides a simple and efficient way to connect to Shredstream service and Geyser gRPC service, allowing you to subscribe to real-time Solana entries and transactions.

<a href="https://solana.com/">
  <img src="https://storage.slv.dev/PoweredBySolana.svg" alt="Powered By Solana" width="200px" height="95px">
</a>

## Features

- **Easy-to-use API** - Simple wrapper around the Shredstream protocols and Geyser gRPC
- **Yellowstone 17.x Geyser API** - Rust exports track `yellowstone-grpc-client` 17.x (`subscribe_with_reconnect` with `GeyserReconnectEvent`, the recommended path; see `examples/geyser_reconnect.rs`) and expose deshred, token-account expansion, cuckoo filter, block footer and `UpdateParent` helpers. Servers on Yellowstone gRPC 17 replay `from_slot` only from the first request of a stream and end an oversized request with `RESOURCE_EXHAUSTED` ([Yellowstone gRPC 17](https://github.com/ValidatorsDAO/solana-stream/blob/main/docs/alpenglow.md#yellowstone-grpc-17-agave-44))
- **Alpenglow block markers** - `deshred_shreds_to_component` and `classify_block_marker` report `UpdateParent`, `BlockFooter` and the other block markers instead of dropping them (see the [migration guide](https://github.com/ValidatorsDAO/solana-stream/blob/main/docs/alpenglow.md))
- **Async Support** - Built with tokio for async/await patterns
- **Type Safety** - Strongly typed Rust interfaces
- **Error Handling** - Comprehensive error types with proper error propagation
- **Streaming** - Efficient streaming of Solana entries and transactions

## UDP Shreds

A dedicated UDP feed lets an application observe Solana entries before execution. Which feed delivers a particular transaction first depends on packet arrival order, loss and receiver load.

Use `data-only` when racing other feeds and a missed transaction is preferable to delaying the next observation for erasure recovery. Use `recover` when you want to detect more transactions from this feed and can spend receive-loop CPU time reconstructing missing data. Ready original data takes the direct path in both modes. Applications that need a confirmed outcome must check commitment downstream.

Rust SDK 5.2.0 adds this selector. Rust SDK 5.1.0 always enables recovery. [Receiver modes and examples](https://github.com/ValidatorsDAO/solana-stream/blob/main/docs/udp-shreds.md#choose-a-recovery-mode)

The optional latency monitor samples the first accepted data shred per slot and bounds pending slots and concurrent RPC lookups. [UDP monitoring](https://github.com/ValidatorsDAO/solana-stream/blob/main/docs/udp-shreds.md#optional-block-time-latency-monitor)

### Try it with Solana Stream SDK

- Sample code (`shreds-udp-rs`, Rust): set any program of your own as the watch target.  
  https://github.com/ValidatorsDAO/solana-stream/tree/main/temp-release/shreds-udp-rs
- Quick start (local): configure `settings.jsonc`, set env like `SOLANA_RPC_ENDPOINT`, then run
  `cargo run -p shreds-udp-rs`
- Dedicated Shreds users: point your Shreds sender to the sample’s `ip:port` to see detections.
- Not on UDP yet? Run it locally or on your own server to explore logs and customize handlers.

### UDP deshred decode troubleshooting

Transaction v1 requires the decoder of SDK 2.0.0 or later (3.0.0 includes it), which
uses the Agave 4.2.2 wire schema for legacy, v0 and v1 entries. SDK 1.4.0 does not
support v1. See the
[migration guide](https://github.com/ValidatorsDAO/solana-stream/blob/main/docs/transaction-v1.md)
before updating. An old decoder can reject valid packets with errors such as
`entry decode failed: invalid value: integer ...`, `continue signal on byte-three`,
`unexpected end of file`, or `alias encoding`.

UDP packet sizes around 1203/1228 bytes are normal Merkle shred sizes and do not by themselves
indicate truncation. If packets arrive but every deshred fails with the errors above, update the
SDK/example before tuning socket buffers or firewall rules.

### Example log

![program hits over UDP Shreds](https://storage.validators.solutions/SolanaStreamSDKUDPClientExample.jpg)

This example comes from the SDK sample; clone and run it to see hits with your own watch target.

## Installation

Add this to your `Cargo.toml`:

```toml
[dependencies]
solana-stream-sdk = "6.3.0"
tokio = { version = "1", features = ["rt-multi-thread", "macros"] }
dotenvy = "0.15"  # Optional: for loading environment variables from .env files
```

UDP shreds (`UdpShredReceiver`, `deshred_shreds_to_component`, …) and the shred decoder
(`solana_stream_sdk::shred`) are behind the `udp` feature, which is off by default:

```toml
[dependencies]
solana-stream-sdk = { version = "6.3.0", features = ["udp"] }
```

Since 5.0 the SDK decodes shreds itself: the Merkle shreds Agave sends, with the
checks Agave's `sanitize` makes, the Merkle root, the leader's signature and deshredding,
tested against `solana-ledger` 4.5.2 on the same bytes. The feature builds neither
`solana-ledger` nor RocksDB, OpenSSL or bzip2, so it needs no `[patch.crates-io]` and no
libclang. To drop shreds the slot's leader did not sign:

```rust,ignore
use solana_stream_sdk::shred::{wire, Shred};

// `leader` is the slot's leader, from the leader schedule (for example
// `RpcClient::get_slot_leaders`) for `wire::get_slot(&payload)`.
if wire::verify_shred(&payload, &leader) {
    let shred = Shred::new_from_serialized_shred(payload)?;
}
```

The UDP receiver does not check leader signatures. `run_shreds_udp` receives, decodes
and deshreds with no hook for a check, so what it emits is unverified. To drop shreds the
leader did not sign, write the receive loop yourself: `UdpShredReceiver::recv_raw`, then
`wire::verify_shred` on the datagram (with the leader of its slot, from a leader schedule
you get from an RPC node you trust), then `decode_udp_datagram` and `insert_shred`. The
`shreds-udp-rs` sample's `main.rs` has such a loop without the signature check: add
`wire::verify_shred` between `recv_raw` and `decode_udp_datagram`.

From 4.x: replace `solana_ledger::shred::Shred` (and `layout`) with
`solana_stream_sdk::shred::Shred` (and `layout`), and remove the `rust-rocksdb`
`[patch.crates-io]` lines and `solana-ledger` unless something else needs them. Some
accessors and layout functions differ or are absent (for example `proof_size()` returns
`u8`, `layout::get_flags` returns `u8`, `Shred::id` is absent); the
[migration guide](https://github.com/ValidatorsDAO/solana-stream/blob/main/docs/migration-v5.md)
lists each with its replacement.

## Usage

For ERPC endpoint access and current plans, use the [ERPC Web Dashboard](https://dashboard.erpc.global/en). Hourly billing lets you test on your own server without a monthly commitment. Use the endpoint shown for your service in the dashboard.

### Quick Start Guide for Sample Shreds Client

Follow these steps to quickly run the sample client provided in this repository:

1. **Clone the repository**

```bash
git clone https://github.com/ValidatorsDAO/solana-stream.git
cd solana-stream
```

2. **Create a `.env` file** (placed in the project root)

```env
SHREDS_ENDPOINT=http://shreds-ams6-1.erpc.global
```

⚠️ **Please note:** This endpoint is a sample and cannot be used as is. Please obtain and configure the appropriate endpoint for your environment.

For Geyser gRPC:

```env
GRPC_ENDPOINT=https://your.geyser.endpoint
X_TOKEN=your_token # Optional
SOLANA_RPC_ENDPOINT="https://edge.erpc.global?api-key=YOUR_API_KEY"
```

⚠️ **Please note:** This endpoint is a sample and cannot be used as is. Please obtain and configure the appropriate endpoint for your environment.

3. **Run the sample client**

```bash
cargo run -p shreds-rs
```

Example code:

- [shreds-rs example](https://github.com/ValidatorsDAO/solana-stream/blob/main/client/shreds-rs/src/main.rs)

For Geyser gRPC:

```bash
cd client/geyser-rs
RUST_LOG=info cargo run
```

Example code:

- [geyser-rs example](https://github.com/ValidatorsDAO/solana-stream/blob/main/client/geyser-rs/src/main.rs)

### Basic Example

```rust
use solana_stream_sdk::{CommitmentLevel, ShredstreamClient};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Connect to the Shredstream proxy
    let mut client = ShredstreamClient::connect("http://shreds-ams6-1.erpc.global").await?;

    // Create a subscription request for a specific account
    let request = ShredstreamClient::create_entries_request_for_account(
        "L1ocbjmuFUQDVwwUWi8HjXjg1RYEeN58qQx6iouAsGF",
        Some(CommitmentLevel::Processed),
    );

    // Subscribe to entries stream
    let mut stream = client.subscribe_entries(request).await?;

    // Process incoming entries
    while let Some(entry) = stream.message().await? {
        println!("Received entry for slot: {}", entry.slot);

        // Deserialize entries
        let entries = solana_stream_sdk::decode_entries(&entry.entries)?;

        for entry in entries {
            println!("Entry has {} transactions", entry.transactions.len());
        }
    }

    Ok(())
}
```

### Using Environment Variables

Create a `.env` file in your project root:

```env
SHREDS_ENDPOINT=http://shreds-ams6-1.erpc.global
```

Then use it in your code:

```rust
use solana_stream_sdk::{CommitmentLevel, ShredstreamClient};
use std::env;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Load environment variables from .env file
    dotenvy::dotenv().ok();

    // Get the shreds endpoint from environment variable
    let endpoint = env::var("SHREDS_ENDPOINT")
        .unwrap_or_else(|_| "http://shreds-ams6-1.erpc.global".to_string());

    let mut client = ShredstreamClient::connect(&endpoint).await?;

    let request = ShredstreamClient::create_entries_request_for_account(
        "L1ocbjmuFUQDVwwUWi8HjXjg1RYEeN58qQx6iouAsGF",
        Some(CommitmentLevel::Processed),
    );

    let mut stream = client.subscribe_entries(request).await?;

    while let Some(entry) = stream.message().await? {
        println!("Received entry for slot: {}", entry.slot);

        let entries = solana_stream_sdk::decode_entries(&entry.entries)?;

        for entry in entries {
            println!("Entry has {} transactions", entry.transactions.len());
        }
    }

    Ok(())
}
```

### UDP pipeline helpers (shreds-udp)

- Layered flow (5 layers): 1) UDP receive/prefilter → 2) FEC buffer → 3) deshred (entry batch or Alpenglow block marker) → 4) watcher/detailer → 5) sink (log/hook).
- `handle_pumpfun_watcher`: one-call convenience wrapper over these stages (legacy default watcher; set your own watch IDs).
- `decode_udp_datagram` + `insert_shred`: tap the pipeline before logging; `ShredInsertOutcome` reports ready/gated/buffered shreds.
- `deshred_shreds_to_component`: convert a ready batch into a `BlockComponentPayload`, either `Entries` or a `BlockMarker` with its `BlockMarkerKind` (`UpdateParent`, `BlockFooter`, ...); `collect_watch_events`: structured watch hits without emitting logs. Pass it the transactions of the `Entries` only. `deshred_shreds_to_entries` still exists but returns an empty vector for a marker, so it cannot report one.
- `ShredsUdpConfig::watch_config_no_defaults()`: define your own watch set; pass your own `MintFinder`/`MintDetailer` via `ProgramWatchConfig`.
- `ShredsUdpState::{remove_batch, mark_completed, mark_suppressed}`: mirror default cleanup.
- SOL values in shreds-udp are instruction limits; actual fills require event/meta data (e.g., Geyser/RPC).
- Generic sample: `cargo run -p shreds-udp-rs --bin generic_logger` (set `GENERIC_WATCH_PROGRAM_IDS` / `GENERIC_WATCH_AUTHORITIES` to watch your own programs).

Why modular? Many users want to do more than print logs (e.g., push to a queue or enrich hits). The layered functions let you plug a custom sink right after detection (`collect_watch_events`), while `handle_pumpfun_watcher` stays available for quick one-call runs.

### Basic Example (Geyser gRPC)

```rust
use solana_stream_sdk::{GeyserGrpcClient, GeyserSubscribeRequest, GeyserCommitmentLevel};
use std::collections::HashMap;
use futures::{SinkExt, StreamExt};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let endpoint = std::env::var("GRPC_ENDPOINT")?;
    let mut client = GeyserGrpcClient::build_from_shared(endpoint)?.connect().await?;

    let request = GeyserSubscribeRequest {
        commitment: Some(GeyserCommitmentLevel::Processed as i32),
        accounts: HashMap::new(),
        transactions: HashMap::new(),
        slots: HashMap::new(),
        blocks: HashMap::new(),
        blocks_meta: HashMap::new(),
        entry: HashMap::new(),
        block_footer: HashMap::new(),
        transactions_status: HashMap::new(),
        accounts_data_slice: vec![],
        from_slot: None,
        ping: None,
    };

    let (mut sink, mut stream) = client.subscribe().await?;
    sink.send(request).await?;

    while let Some(update) = stream.next().await {
        println!("Received: {:?}", update?);
    }

    Ok(())
}
```

### Custom Subscription Request (Server-Side Filtered Shreds gRPC & Shreds QUIC)

`ShredsFilter` builds pre-execution server-side filters shared across both **Shredstream gRPC** (`ShredstreamClient`) and **Shreds QUIC** (`ShredsQuicClient`, `1 tx = 1 QUIC Datagram` with `0 ms` Head-of-Line blocking):

```rust
use solana_stream_sdk::{ShredsFilter, ShredsQuicClient, ShredstreamClient};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Unified filter builder: match transactions referencing target program or account address(es)
    let filter = ShredsFilter::for_accounts(["6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P"]);

    // Option A — Shredstream gRPC (`SubscribeEntries`, automatic zstd decompression):
    let mut grpc = ShredstreamClient::connect("http://shreds-ams6-1.erpc.global").await?;
    let mut entries = grpc.subscribe_with_filter(filter.clone()).await?;
    if let Some(entry) = entries.message().await? {
        println!("gRPC slot={} bytes={}", entry.slot, entry.entries.len());
    }

    // Option B — Shreds QUIC (`erpc-shreds-quic-v1`, 0 ms HOL blocking per transaction):
    let mut quic = ShredsQuicClient::connect_with_filter("shreds-ams6-1.erpc.global:443", filter).await?;
    while let Some(tx) = quic.next().await? {
        let decoded = tx.decode()?;
        println!(
            "QUIC slot={} sig={:?} instructions={}",
            tx.slot,
            tx.signature_bs58(),
            decoded.message.instructions().len()
        );
    }

    Ok(())
}
```

### Custom Subscription Request (Geyser gRPC)

```rust
use solana_stream_sdk::{
    GeyserSubscribeRequest,
    GeyserSubscribeRequestFilterAccounts,
    GeyserCommitmentLevel,
    GeyserGrpcClient,
};
use std::collections::HashMap;
use futures::{SinkExt, StreamExt};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let endpoint = std::env::var("GRPC_ENDPOINT")?;
    let mut client = GeyserGrpcClient::build_from_shared(endpoint)?.connect().await?;

    let mut accounts = HashMap::new();
    accounts.insert(
        "example".to_string(),
        GeyserSubscribeRequestFilterAccounts {
            account: vec!["EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v".to_string()],
            owner: vec![],
            filters: vec![],
            nonempty_txn_signature: None,
            cuckoo_accounts_filter: None,
        },
    );

    let request = GeyserSubscribeRequest {
        commitment: Some(GeyserCommitmentLevel::Confirmed as i32),
        accounts,
        transactions: HashMap::new(),
        slots: HashMap::new(),
        blocks: HashMap::new(),
        blocks_meta: HashMap::new(),
        entry: HashMap::new(),
        block_footer: HashMap::new(),
        transactions_status: HashMap::new(),
        accounts_data_slice: vec![],
        from_slot: None,
        ping: None,
    };

    let (mut sink, mut stream) = client.subscribe().await?;
    sink.send(request).await?;

    while let Some(update) = stream.next().await {
        println!("Update: {:?}", update?);
    }

    Ok(())
}
```

## API Reference

### `ShredstreamClient`

The main client for connecting to the Shredstream gRPC service (with automatic `zstd` and `gzip` response decompression).

#### Methods

- `connect(endpoint: impl AsRef<str>) -> Result<Self>` – Connect to a Shredstream endpoint and initialize the client.
- `subscribe_entries(&mut self, request: SubscribeEntriesRequest) -> Result<impl Stream>` – Subscribe to real-time Solana entries.
- `subscribe_with_filter(&mut self, filter: impl Into<SubscribeEntriesRequest>) -> Result<impl Stream>` – Subscribe using an ergonomic `ShredsFilter` or `SubscribeEntriesRequest`.
- `create_entries_request_for_account(account: impl AsRef<str>, commitment: Option<CommitmentLevel>) -> SubscribeEntriesRequest` – Helper to create account-specific subscription requests.
- `create_entries_request_for_accounts(accounts: Vec<String>, owners: Vec<String>, filters: Vec<SubscribeRequestFilterAccountsFilter>, commitment: Option<CommitmentLevel>) -> SubscribeEntriesRequest` – Helper to create multi-account subscription requests.
- `create_entries_request_for_transactions(filter_name: impl Into<String>, vote: Option<bool>, account_include: Vec<String>, account_exclude: Vec<String>, account_required: Vec<String>) -> SubscribeEntriesRequest` – Helper to create transaction-filtered subscription requests.
- `create_empty_entries_request() -> SubscribeEntriesRequest` – Create an empty request for further customization.

### `ShredsQuicClient` & `ShredsFilter`

Client for **ERPC Shreds QUIC** (`erpc-shreds-quic-v1`, `1 tx = 1 QUIC Datagram` with `0 ms` Head-of-Line blocking and unidirectional stream spill for oversized transactions) and shared server-side filter builders.

- `ShredsQuicClient::connect(endpoint: impl AsRef<str>) -> Result<ShredsQuicSubscription, ShredsQuicError>` – Connect to a Shreds QUIC endpoint with default stream settings.
- `ShredsQuicClient::connect_with_filter(endpoint: impl AsRef<str>, filter: impl Into<ShredsFilter>) -> Result<ShredsQuicSubscription, ShredsQuicError>` – Connect to a Shreds QUIC endpoint with an explicit server-side filter.
- `ShredsQuicClient::endpoint(endpoint: impl AsRef<str>) -> ShredsQuicEndpointBuilder` – Configure custom timeouts, auth token, SNI, or pinned Ed25519 certificate settings before `.connect().await`.
- `ShredsFilter::{new, unfiltered, for_accounts}` – Build pre-execution server-side transaction and static account filters shared across `ShredstreamClient` and `ShredsQuicClient`.
- `decode_entries(&[u8])` / `decode_transaction(&[u8])` – Decode full entry batches or a single raw transaction (`ShredsQuicTransaction::decode()`).

### `GeyserGrpcClient`

Client for interacting with Solana via the Geyser gRPC service.

#### Methods

- `build_from_shared(endpoint: impl Into<String>) -> Result<GeyserGrpcClient>` – Initialize the client builder with a shared endpoint URL.
- `connect() -> Result<GeyserGrpcClient>` – Establish a connection to the configured gRPC endpoint.
- `subscribe() -> Result<(Sink, Stream)>` – Open a bidirectional subscription stream to Geyser for real-time data exchange.

### Error Types

The SDK provides a comprehensive `SolanaStreamError` enum that covers:

- `Transport` – Network or transport errors
- `Status` – gRPC status errors
- `Serialization` – Data serialization and deserialization errors
- `Connection` – Connection-related issues
- `Configuration` – Invalid configuration errors
- `IO` – Input/output errors
- `SerdeJsonc` – Errors related to parsing JSONC
- `InvalidUri` – URI parsing errors
- `Builder` – Errors during client builder initialization
- `SendError` – Errors during message sending
- `Client` – Errors within the Geyser gRPC client
- `UrlParse` – URL parsing errors

### Re-exported Types

For convenience, the following types are re-exported:

#### Shreds Protocol

- `CommitmentLevel`
- `SubscribeEntriesRequest`
- `SubscribeRequestFilterAccounts`
- `SubscribeRequestFilterSlots`
- `SubscribeRequestFilterTransactions`

#### Geyser gRPC Protocol

- `GeyserCommitmentLevel`
- `GeyserSubscribeRequest`
- `GeyserSubscribeRequestFilterAccounts`
- `GeyserSubscribeDeshredRequest`
- `GeyserSubscribeRequestFilterDeshredTransactions`
- `GeyserTokenAccountExpansionControlFlag`
- `GeyserCompressedAccountFilterSet`
- `GeyserSubscribeRequestFilterBlockFooter`
- `GeyserSubscribeRequestFilterBlocks`
- `GeyserSubscribeRequestFilterBlocksMeta`
- `GeyserSubscribeRequestFilterEntry`
- `GeyserSubscribeRequestFilterSlots`
- `GeyserSubscribeRequestFilterTransactions`
- `GeyserSubscribeUpdate`
- `GeyserSubscribeUpdateAccountInfo`
- `GeyserSubscribeUpdateDeshredUpdateParent`
- `GeyserSubscribeUpdateEntry`
- `GeyserSubscribeUpdateTransactionInfo`
- `GeyserUpdateBlockFooter`
- `GeyserUpdateEntryUpdateParent`

#### Alpenglow block markers

- `BlockComponentPayload`, `BlockMarkerKind`, `classify_block_marker`, `decode_block_component`
- `deshred_shreds_to_component` (with the `udp` feature)
- `solana_entry`, the `solana-entry` crate, for the marker types inside `BlockComponentPayload::BlockMarker`

## Requirements

- Rust 1.99.1 or later
- Tokio runtime for async operations

## Server-Side Filtering Scope

- **Shreds gRPC (`SubscribeEntries`):** Supports pre-execution server-side transaction address filtering (`account_include`, `account_exclude`, `account_required`, `signature`) and static `accounts.account` matching at `CommitmentLevel::Processed` (or `None`). Because Shreds arrive before execution, `Confirmed` / `Finalized` commitment and post-execution filters (`failed`, account `memcmp`/`datasize`/`lamports`) are not applicable on Shreds gRPC.
- **Geyser gRPC (`Subscribe`):** Supports full post-execution account, transaction, block, and slot filtering across `Processed`, `Confirmed`, and `Finalized` commitment levels.

Report SDK issues or suggestions at: https://github.com/ValidatorsDAO/solana-stream/issues

For ERPC account or endpoint support, use the support section of the [ERPC Web Dashboard](https://dashboard.erpc.global/en).

## License

The package is available as open source under the terms of the
[Apache-2.0 License](https://www.apache.org/licenses/LICENSE-2.0).

## Code of Conduct

Everyone interacting in the Validators DAO project’s codebases, issue trackers, chat rooms
and mailing lists is expected to follow the
[code of conduct](https://github.com/ValidatorsDAO/solana-stream/blob/main/CODE_OF_CONDUCT.md).
