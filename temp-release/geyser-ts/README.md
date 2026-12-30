# Geyser-TS

A TypeScript client for streaming Solana data using Yellowstone gRPC Geyser plugin.

## Quick Start

### Prerequisites

- Node.js 22 or 24 (LTS)
- pnpm (recommended) or npm
- Access to a Yellowstone gRPC endpoint

### Installation

1. Clone or download this project
2. Install dependencies:

```bash
pnpm install
# or
npm install
```

3. Set up environment variables:

```bash
cp .env.example .env
# Edit .env with your configuration
```

4. Run the client:

```bash
pnpm dev
# or
npm run dev
```

## Configuration

Create a `.env` file with the following configuration:

```env
# Optional: required only if your endpoint enforces auth
X_TOKEN=your_token_here
GEYSER_ENDPOINT=http://grpc-ams1.erpc.global
SOLANA_RPC_ENDPOINT="https://edge.erpc.global?api-key=YOUR_API_KEY"
```

⚠️ **Please note:** This endpoint is a sample and cannot be used as is. Please obtain and configure the appropriate endpoint for your environment.

## Optional Runtime Settings

Enable metrics/drop/subscription logs with environment flags:

```env
# Log periodic metrics (queue size, rates, drops)
GEYSER_LOG_METRICS=1

# Log drop warnings when backpressure kicks in
GEYSER_LOG_DROPS=1

# Log when subscription requests are sent
GEYSER_LOG_SUBSCRIBE=1
```

## Production-Ready Best Practices

- Ping/Pong handling to keep Yellowstone gRPC streams alive
- Streams with `subscribeWithReconnect()`: the stream reconnects by itself, replays from the last confirmed slot and emits `Disconnected` with the banks to discard (`onDisconnected` in `src/index.ts`)
- When the stream gives up, subscribes again with exponential backoff and `fromSlot` gap recovery, sent as the first request of the new stream: Yellowstone gRPC 17 replays only that request ([Yellowstone gRPC 17](https://github.com/ValidatorsDAO/solana-stream/blob/main/docs/alpenglow.md#yellowstone-grpc-17-agave-44))
- After a long cut (about a minute), the server no longer has the slot to resume from and refuses it; a server without a replay window always does. The runner then continues from the oldest slot the server has, or at the live tip, and calls `onUpdatesLost`: updates may be missing and nothing resends them, so load the current state again there, over RPC for example
- Subscribes again when nothing arrived for 30 s, not even the server's ping (every 10 s): a connection can stop delivering without an error. Change it with `idleTimeoutMs`; `0` turns it off. With filters that match rarely, the position after such a silence is the last update you received, or the slot the stream started at, so `onUpdatesLost` can follow a short one too
- Stops when the server rejects the request with `RESOURCE_EXHAUSTED` (larger than the server's `max_decoding_message_size`), except in the first 2 minutes after a silence, when a limit on streams can still count the old connection: reconnecting would send it again, so `runGeyser` throws and the process exits with status 1 and the server's message. Send a smaller request (fewer accounts, owners or filters)
- The runner processes accepted updates and the other events in arrival order. Return the promise for asynchronous work from `onUpdate`, `onDisconnected` or `onUpdatesLost`. The next handler starts when that promise settles. Handler errors are logged and processing continues.
- The queue holds up to `maxQueueSize` waiting events (default 10,000), plus one running handler. When full, it drops incoming updates. The other events may use 64 additional queue slots. If the reserve also fills, the runner closes the stream and reports an error. Rebuild application state before restarting after this error. Set filters and queue capacity for your handler's sustained rate.
- A terminal subscription error stops the metrics timer, clears waiting events and rejects `runGeyser` immediately. An already-running handler owns its promise and may still finish. Applications that cancel external work can do so in their error handler.
- Code-based subscription filters in TypeScript (`src/utils/filter.ts`)
- Optional runtime metrics logging (rates, queue size, drops)
- Default filters drop failed transactions and target specific addresses (set `vote: false` for pre-Alpenglow compatibility)

Tip: start with slots, then add filters as needed. When resuming from `fromSlot`,
duplicates are expected.

## Usage

The client will connect to the configured Yellowstone gRPC endpoint and stream Solana data.

## Notes on Meta/Events

- Shreds-only pipelines can decode instruction data but do not include execution meta/logs.
- For exact fills or program events, use Yellowstone gRPC transaction updates and/or RPC `getTransaction` (confirmed/finalized).

To customize streaming and trading logic, edit these files:

- `src/index.ts`: `onUpdate`/`onTransaction`/`onAccount` hooks (add trading logic here)
- `src/utils/filter.ts`: subscription filters (TypeScript, `CommitmentLevel` enums)
- `src/handlers/logUpdate.ts`: console logging helpers (optional)
- `src/handlers/latency.ts`: latency tracking helper

Example hook:

```typescript
const onTransaction = (transactionUpdate: any) => {
  // TODO: Add your trade logic here.
}
```

## Dependencies

This project uses:

- `@triton-one/yellowstone-grpc` - Main gRPC client for Yellowstone
- `@solana/web3.js` - Solana JavaScript SDK
- `dotenv` - Environment variable loading

## Scripts

- `pnpm dev` - Run in development mode
- `pnpm build` - Build for production
- `pnpm start` - Run built version

## Example Output

The client will log streaming data from the Solana blockchain including accounts, transactions, slots, and blocks based on your subscription configuration.

## Development

Build the project:

```bash
pnpm build
```

Run in development mode with hot reload:

```bash
pnpm dev
```

## License

MIT License

## More Information

For more details about Yellowstone gRPC and Solana streaming:

- [Yellowstone gRPC Documentation](https://github.com/rpcpool/yellowstone-grpc)
- [Solana Web3.js Documentation](https://solana-labs.github.io/solana-web3.js/)
- [GitHub Repository](https://github.com/ValidatorsDAO/solana-stream)
