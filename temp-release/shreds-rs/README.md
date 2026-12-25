> Alpenglow has been active on Solana mainnet-beta since epoch 1064 (2026-10-21). It adds block markers to entry streams and changes the Yellowstone protocol. SDK 3.0.0 supports it — see the [Alpenglow migration guide](https://github.com/ValidatorsDAO/solana-stream/blob/main/docs/alpenglow.md).

> Transaction v1 is live on Solana mainnet (since epoch 1035, 2026-09-15). SDK 2.0.0 and later / entry decoder 2.5.0 decode it — see the [migration guide](https://github.com/ValidatorsDAO/solana-stream/blob/main/docs/transaction-v1.md).

<p align="center">
  <a href="https://slv.dev/" target="_blank">
    <img src="https://storage.validators.solutions/SolanaStreamSDK.jpg" alt="SolanaStreamSDK" />
  </a>
  <a href="https://twitter.com/intent/follow?screen_name=ValidatorsDAO" target="_blank">
    <img src="https://img.shields.io/twitter/follow/ValidatorsDAO.svg?label=Follow%20@ValidatorsDAO" alt="Follow @ValidatorsDAO" />
  </a>
  <a href="https://www.npmjs.com/package/@validators-dao/solana-stream-sdk">
    <img alt="NPM Version" src="https://img.shields.io/npm/v/@validators-dao/solana-stream-sdk?color=268bd2&label=version&logo=npm">
  </a>
  <a href="https://www.npmjs.com/package/@validators-dao/solana-stream-sdk">
    <img alt="NPM Downloads" src="https://img.shields.io/npm/dt/@validators-dao/solana-stream-sdk?color=cb4b16&label=npm%20downloads">
  </a>
  <a aria-label="License" href="https://github.com/ValidatorsDAO/solana-stream/blob/main/LICENSE.txt">
    <img alt="" src="https://badgen.net/badge/license/Apache/blue">
  </a>
  <a aria-label="Code of Conduct" href="https://github.com/ValidatorsDAO/solana-stream/blob/main/CODE_OF_CONDUCT.md">
    <img alt="" src="https://img.shields.io/badge/Contributor%20Covenant-2.1-4baaaa.svg">
  </a>
</p>

# Shreds-RS

A Rust client for streaming Solana shreds data using `solana-stream-sdk` 6.2.0.

<a href="https://solana.com/">
  <img src="https://storage.slv.dev/PoweredBySolana.svg" alt="Powered By Solana" width="200px" height="95px">
</a>

## Quick Start

### Prerequisites

- Rust 1.99.1 or later
- Access to a Solana shreds streaming endpoint

### Installation

1. Clone or download this project
2. `cd temp-release/shreds-rs`
3. Set up environment variables:

```bash
cp .env.example .env
# Edit .env with your configuration
```

4. Run the client:

```bash
RUST_LOG=info cargo run
```

## Configuration

Create a `.env` file with the following configuration:

```env
SHREDS_ENDPOINT=http://shreds-ams6-1.erpc.global
SOLANA_RPC_ENDPOINT="https://edge.erpc.global?api-key=YOUR_API_KEY"
```

⚠️ **Please note:** This endpoint is a sample and cannot be used as is. Please obtain and configure the appropriate endpoint for your environment.

## Usage

```rust
    // The filter is experimental
    let request = ShredstreamClient::create_entries_request_for_accounts(
        vec![],
        vec![],
        vec![],
        Some(CommitmentLevel::Processed),
    );

    run_shreds_stream(&endpoint, request, IDLE_TIMEOUT, |data| async move {
        println!("slot {}", data.slot);
    })
    .await;
```

`run_shreds_stream` (`src/stream.rs`) subscribes again when the stream ends, fails, cannot be
opened, or delivers nothing for 30 s, and logs why. Shreds are not replayed: what was sent in
between is lost.

## Dependencies

This project targets `solana-stream-sdk` 6.2.0:

- `solana-stream-sdk = "6.2.0"` - Main SDK for Solana streaming (its `ShredstreamClient` opens 16 MiB HTTP/2 receive windows)
- `tokio` - Async runtime
- `dotenvy` - Environment variable loading
- `solana_stream_sdk::decode_entries` - legacy, v0 and v1 wire decoding

## Example Output

```
Slot 349218153, Entry #14
  ⏰ BlockTime: 2025-06-26T00:57:41.000Z
  📥 ReceivedAt: 2025-06-26T00:57:42.466Z
  🚀 Adjusted Latency: 966 ms

Slot 349218153, Entry #15
  ⏰ BlockTime: 2025-06-26T00:57:41.000Z
  📥 ReceivedAt: 2025-06-26T00:57:42.477Z
  🚀 Adjusted Latency: 977 ms

📊 Average Latency (last 420 entries): 665.11 ms

Slot 349218154, Entry #1
  ⏰ BlockTime: 2025-06-26T00:57:42.000Z
  📥 ReceivedAt: 2025-06-26T00:57:42.506Z
  🚀 Adjusted Latency: 6 ms

📊 Average Latency (last 420 entries): 664.33 ms
```

## ⚠️ Experimental Filtering Feature Notice

The filtering functionality provided by this SDK is currently experimental. Occasionally, data may not be fully available, and filters may not be applied correctly.

If you encounter such cases, please report them by opening an issue at: https://github.com/ValidatorsDAO/solana-stream/issues

Your feedback greatly assists our debugging efforts and overall improvement of this feature.

Other reports and suggestions are also highly appreciated.

For ERPC account or endpoint support, use the support section of the [ERPC Web Dashboard](https://dashboard.erpc.global/en).

## Development

Build the project:

```bash
cargo build
```

Run in development mode:

```bash
cargo run
```

## License

MIT License

## More Information

For more details about the Solana Stream SDK, visit:

- [GitHub Repository](https://github.com/ValidatorsDAO/solana-stream)
- [Crates.io](https://crates.io/crates/solana-stream-sdk)
