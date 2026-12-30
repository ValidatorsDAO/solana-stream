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

# Solana Geyser Client Example (geyser-rs)

Resilient Geyser gRPC sample using the [solana-stream-sdk](https://github.com/ValidatorsDAO/solana-stream). It shows how to filter transactions/accounts/slots/blocks and keep the stream healthy in production (ping/pong, backoff, gap recovery).

<a href="https://solana.com/">
  <img src="https://storage.slv.dev/PoweredBySolana.svg" alt="Powered By Solana" width="200px" height="95px">
</a>

## Quick start

1) `cd client/geyser-rs` (or `cd temp-release/geyser-rs` for the temp bundle)
2) Provide env:
```env
GRPC_ENDPOINT=https://your-geyser-grpc-endpoint
X_TOKEN=your_token_if_needed    # optional header for auth
SOLANA_RPC_ENDPOINT=https://api.mainnet-beta.solana.com
CONFIG_PATH=./config.jsonc      # optional override
```
3) Edit `config.jsonc` (JSONC allowed). Example filters are below.
4) Run:
```bash
RUST_LOG=info cargo run
```

## What this sample includes (best-practice defaults)
- Config-driven filters for transactions/accounts/slots/blocks; sample tx filter removes failed tx and targets specific addresses (sets `vote: false` for pre-Alpenglow compatibility)
- Ping/Pong handling to keep Yellowstone gRPC connections alive
- Streams with `subscribe_with_reconnect`: the stream reconnects by itself, replays from the last confirmed slot and sends `StreamEvent::Disconnected` with the banks to discard (handled in `src/handlers/processor.rs`)
- When the stream gives up, subscribes again with `from_slot` (the slot the stream named when it dropped, else one before the last seen slot), sent as the first request of the new stream: Yellowstone gRPC 17 replays only that request ([Yellowstone gRPC 17](https://github.com/ValidatorsDAO/solana-stream/blob/main/docs/alpenglow.md#yellowstone-grpc-17-agave-44))
- After a long cut (about a minute), the server no longer has the slot to resume from and refuses it; a server without a replay window always does. The runner then continues from the oldest slot the server has, or at the live tip, and sends `StreamEvent::UpdatesLost`: updates may be missing and nothing resends them, so load the current state again there, over RPC for example
- Subscribes again when nothing arrived for 30 s, not even the server's ping (every 10 s): a connection can stop delivering without an error (`IDLE_TIMEOUT` in `src/runtime/runner.rs`). With filters that match rarely, the position after such a silence is the last update you received, or the slot the stream started at, so `UpdatesLost` can follow a short one too
- Exponential reconnect backoff that resets after successful traffic
- Stops when the server rejects the request with `RESOURCE_EXHAUSTED` (larger than the server's `max_decoding_message_size`), except in the first 2 minutes after a silence, when a limit on streams can still count the old connection: reconnecting would send it again, so the binary exits with status 1 and the server's message. Send a smaller request (fewer accounts, owners or filters)
- Ingress/processing split via a bounded channel (10_000); slow consumers are warned and updates may be dropped when full
- Latency monitor using `SOLANA_RPC_ENDPOINT` for blocktime lookups

## Where to edit
- Trading and detection logic: `src/handlers/processor.rs`
- Filters: `config.jsonc`
- Runtime wiring: `src/main.rs` (helpers live under `src/runtime` and `src/utils`)

### macOS libclang note
If you hit `@rpath/libclang.dylib` errors (common on Apple Silicon), point bindgen at Homebrew LLVM:
```bash
export LIBCLANG_PATH=/opt/homebrew/opt/llvm/lib
```
Do not set `DYLD_LIBRARY_PATH` to it: Rust 1.99 is built on LLVM 23 and stops with
`LLVM version mismatch` when it loads an older Homebrew `libLLVM.dylib`.
Then run `cargo run` as usual.

## Sample `config.jsonc`

The defaults drop failed transactions and target an example address (`vote: false` is retained for shared-filter compatibility); expand as needed.

```jsonc
{
  "commitment": "Processed",
  "transactions": {
    "example": {
      "account_include": ["6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P"],
      "account_exclude": [],
      "account_required": [],
      "vote": false,
      "failed": false
    },
  },
  "accounts": {
    "example": {
      "account": [],
      "owner": [],
      "filters": [],
    },
  },
  "slots": {
    "example": {
      "filter_by_commitment": true,
      "interslot_updates": false,
    },
  },
  "blocks": {
    "example": {
      "account_include": [],
      "include_transactions": true,
      "include_accounts": false,
      "include_entries": false,
    },
  },
  "blocks_meta": {
    "example": {},
  },
  "entry": {
    "example": {},
  },
}
```

⚠️ The sample endpoints above are placeholders—configure your own Geyser gRPC endpoint and auth token.

## Notes
- `CONFIG_PATH` can point to any JSONC file; default is `config.jsonc` in this folder.
- `SOLANA_RPC_ENDPOINT` is only used for blocktime/latency logging; the stream itself is pure gRPC.
- Adjust `UPDATE_CHANNEL_CAPACITY` in `src/main.rs` if you need tighter or looser backpressure.

If you encounter issues or have suggestions, please open an issue:

- [GitHub Issues](https://github.com/ValidatorsDAO/solana-stream/issues)

For ERPC account or endpoint support, use the support section of the [ERPC Web Dashboard](https://dashboard.erpc.global/en).

## License

Open source under the [Apache-2.0 License](https://www.apache.org/licenses/LICENSE-2.0).

## Code of Conduct

Everyone interacting in Validators DAO project’s repositories is expected to follow the [code of conduct](https://github.com/ValidatorsDAO/solana-stream/blob/main/CODE_OF_CONDUCT.md).
