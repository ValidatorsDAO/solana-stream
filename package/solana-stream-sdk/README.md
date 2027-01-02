> Alpenglow has been active on Solana mainnet-beta since epoch 1064 (2026-10-21). It adds block markers to entry streams and changes the Yellowstone protocol. SDK 3.0.0 supports it — see the [Alpenglow migration guide](https://github.com/ValidatorsDAO/solana-stream/blob/main/docs/alpenglow.md).
> **4.0** moves to the Yellowstone gRPC 17 clients and the Agave 4.4 crates, and makes the reconnecting subscription (`subscribe_with_reconnect` / `subscribeWithReconnect`) the recommended way to stream Geyser updates. See the [4.0 migration guide](https://github.com/ValidatorsDAO/solana-stream/blob/main/docs/migration-v4.md).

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

# @validators-dao/solana-stream-sdk

Solana Stream SDK by Validators DAO - A TypeScript SDK for streaming Solana blockchain data.

<a href="https://solana.com/">
  <img src="https://storage.slv.dev/PoweredBySolana.svg" alt="Powered By Solana" width="200px" height="95px">
</a>

## What's New in v4.6.0

- `@validators-dao/solana-stream-sdk/shreds` is a second entry with the Shreds clients, the filters and the decoders, without the Geyser client. Use it on Linux ARM64, where the main entry does not load ([below](#shreds-only-and-linux-arm64)).

## What's New in v4.5.0

- `subscribeShredsQuic` streams server-filtered Solana transactions over **ERPC Shreds QUIC** (`erpc-shreds-quic-v1`, TLS 1.3 over UDP port 443) with `0 ms` Head-of-Line blocking (`1 tx = 1 QUIC Datagram`, spilling oversized transactions automatically to unidirectional QUIC streams), backed by `ShredsQuicNativeClient` in `@validators-dao/solana-shreds-client` `2.4.0`.
- `shredsFilter` (`shredsFilter.forAccounts([...])`, `shredsFilter.transactions({...})`) and `toShredsRequest` build server-side address filters (`accountInclude`, `accountExclude`, `accountRequired`, `signature`, `accounts`, and optional Geyser-compatible `vote`) shared across `subscribeShreds` (gRPC) and `subscribeShredsQuic` (QUIC).
- `decodeTransaction` decodes a single raw Solana transaction (`legacy`, `v0`, or SIMD-0385 `v1`), such as `tx.rawTx` from `subscribeShredsQuic`, and `decodeEntries` reads contiguous SIMD-0385 `v1` instruction headers directly from the input view without intermediate scratch arrays.
- `subscribeShreds` negotiates transparent `zstd` and `gzip` frame decompression on Shredstream gRPC (`SubscribeEntries`).

## What's New in v4.4.0

- `GeyserClient` takes every update that has arrived at once, where the upstream client asks for each on its own. A busy stream costs about a third of the CPU time, and your handler keeps up with three to four times as many updates ([numbers](https://github.com/ValidatorsDAO/solana-stream/blob/main/docs/performance.md#geyser-updates-to-your-handler)). Your code stays the same: the methods, streams, updates, options and errors are those of the upstream client.
- When a server ends a stream, a slow reader still gets every update that arrived. The upstream client drops the ones it has read ahead, up to 15, and `for await` throws `ERR_STREAM_PREMATURE_CLOSE`.

## What's New in v4.3.0

- `subscribeShreds` gets the bytes of an update from the native client as they are. In 4.2.0, every byte became a number in a JSON text and was read back, which was most of the work of receiving a large update. Your code stays the same.

## What's New in v4.2.0

- `decodeEntries` decodes the `entries` bytes of a Shreds update into typed objects with one shape for legacy, v0 and v1 transactions. In what `decodeSolanaEntries` returns, `accountKeys` of a legacy or v0 message starts with its length, so `accountKeys[programIdIndex]` is the wrong account. `decodeSolanaEntries` is unchanged; move to `decodeEntries` ([below](#decoding-entries)).
- `subscribeShreds` streams entries with types. Your application learns that a stream ended and why, `reconnect: true` subscribes again, and `close()` ends the subscription ([below](#shreds-client)). `ShredsClient` keeps its types and arguments. A stream that ends now also writes a line to stderr there; nothing subscribes again.
- `GeyserClient` has its types in a project with `module: nodenext` or `node16`. You can remove a workaround such as `// @ts-expect-error`. A fake client in a test, such as `{ subscribe: async () => null }`, needs a cast there now, as it already did with a bundler.
- `@triton-one/yellowstone-grpc` 10.1.0.

## What's New in v4.1.0

- `GeyserClient` opens 16 MiB HTTP/2 stream and connection receive windows, with adaptive window sizing off, instead of the upstream defaults ([below](#high-throughput-geyser-grpc-receive-windows)). It takes the same constructor arguments as before, and channel options you pass win.
- New exports: `geyserChannelOptions`, `DEFAULT_GEYSER_CHANNEL_OPTIONS`, `HIGH_THROUGHPUT_GRPC_WINDOW_BYTES`.
- The SDK loads on macOS 27. 4.0.0 depends on `@validators-dao/solana-shreds-client` 2.0.0, whose macOS binaries macOS 27 refuses (`mis-aligned LINKEDIT string pool`), so `import` failed even for Geyser only. 4.1.0 depends on 2.0.1; remove any `overrides` you set for it.

## What's New in v4.0.0

- Yellowstone gRPC 17 (Rust) and `@triton-one/yellowstone-grpc` 10 (TypeScript), with Agave 4.4.1-based Solana Rust types.
- Recommended resilient subscriptions: `subscribe_with_reconnect` and `subscribeWithReconnect`, including explicit disconnected/partial-bank notifications and replay.
- Alpenglow block-marker support continues from SDK v3; v4 updates client integration and exposed types.
- Independent local tests measured about **108×** faster Rust UDP internal datagram processing, about **4×** higher TypeScript event-queue throughput, and a **552 → 103 ms** receive-resumption interval following local gRPC disconnects. These are different benchmarks, not cumulative or end-to-end network performance. [Measurement details](https://github.com/ValidatorsDAO/solana-stream/pull/129).

## Production-Ready Geyser Client (TypeScript Best Practices)

- Reconnecting subscription `subscribeWithReconnect()` (`@triton-one/yellowstone-grpc` 10): replays from the last confirmed slot and emits `{ type: 'Disconnected', partialBanks, replayFromSlot }` for each dropped connection
- Ping/Pong handling to keep Yellowstone gRPC streams alive
- Exponential reconnect backoff plus `fromSlot` gap recovery, sent as the first request of each new stream. After a long cut (about a minute) the server no longer has that slot and answers `OUT_OF_RANGE`: subscribe again from the oldest slot it has, which the message names, or without `fromSlot`, and load what you missed over RPC. The linked runner does the first and tells your handler
- Subscribes again when nothing arrives for 30 s, not even the server's ping
- Stops with the server's message when a request is rejected with `RESOURCE_EXHAUSTED` (larger than the server accepts) instead of reconnecting
- Bounded in-memory queue with drop logging for backpressure safety
- Update subscriptions by writing a new request to the stream (no reconnect). From Yellowstone gRPC 17 the server ignores `fromSlot` in such a request: only the first request of a stream replays, so open a new stream to replay ([Yellowstone gRPC 17](https://github.com/ValidatorsDAO/solana-stream/blob/main/docs/alpenglow.md#yellowstone-grpc-17-agave-44))
- Optional runtime metrics logging (rates, queue size, drops)
- Default Geyser filters drop failed transactions (and set `vote: false` for pre-Alpenglow compatibility); target program/account address filters reduce traffic

Tip: start with slots, then add filters as needed. When resuming from `fromSlot`,
duplicates are expected.

## High-throughput Geyser gRPC receive windows

From 4.1.0, the SDK's `GeyserClient` keeps the upstream Yellowstone constructor arguments but applies 16 MiB **stream and connection** HTTP/2 receive windows with adaptive window sizing disabled. This avoids an accidental low receive-window throughput ceiling. User-provided channel options take precedence, including an explicit choice to re-enable adaptive window sizing.

```typescript
import { GeyserClient } from '@validators-dao/solana-stream-sdk'

// Fixed high-throughput windows on both HTTP/2 levels by default.
const client = new GeyserClient(endpoint, xToken)

// Example override: enlarge both windows for a separately measured workload.
const larger = new GeyserClient(endpoint, xToken, {
  grpcInitialStreamWindowSize: 32 * 1024 * 1024,
  grpcInitialConnectionWindowSize: 32 * 1024 * 1024,
  grpcHttp2AdaptiveWindow: false,
})
```

4.0.0 and earlier use the upstream defaults. See the [ERPC gRPC receive-window FAQ](https://erpc.global/en/faq/grpc/general/) for the 16 KiB vs 16 MiB measurement. A large window does not fix slow decoding, an under-provisioned host, or server-side fair-use limits.

## Performance Highlights

- NAPI-powered Geyser gRPC and Shreds client/decoder for high-throughput streaming
- TypeScript ergonomics with native performance under the hood

## Installation

```bash
npm install @validators-dao/solana-stream-sdk
```

Or with pnpm:

```bash
pnpm add @validators-dao/solana-stream-sdk
```

In the first 24 hours of a version, name it, for example `pnpm add @validators-dao/solana-stream-sdk@4.6.1`. Without a version, pnpm 11 and 12 take the newest that is more than 24 hours old.

### Shreds only, and Linux ARM64

From 4.6.0, `@validators-dao/solana-stream-sdk/shreds` has the Shreds clients, the filters and the decoders, and does not load the Geyser client:

```typescript
import { decodeEntries, subscribeShreds } from '@validators-dao/solana-stream-sdk/shreds'
```

On Linux ARM64 (glibc), import from this path. `@triton-one/yellowstone-grpc`, which the Geyser client needs, has no binary for that platform ([upstream](https://github.com/rpcpool/yellowstone-grpc/issues/943)), so importing `@validators-dao/solana-stream-sdk` fails there.

## Usage

### Geyser Client (TypeScript)

For a production-ready runner (reconnects, backpressure handling, metrics),
see https://github.com/ValidatorsDAO/solana-stream/tree/main/client/geyser-ts.

Minimal SDK usage (filters defined in code):

```typescript
import {
  CommitmentLevel,
  SubscribeRequestFilterTransactions,
  GeyserClient,
  bs58,
} from '@validators-dao/solana-stream-sdk'
import 'dotenv/config'

const PUMP_FUN_PROGRAM_ID = '6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P'

const pumpfun: SubscribeRequestFilterTransactions = {
  vote: false,
  failed: false,
  accountInclude: [PUMP_FUN_PROGRAM_ID],
  accountExclude: [],
  accountRequired: [],
}

const request = {
  accounts: {},
  slots: {},
  transactions: { pumpfun },
  transactionsStatus: {},
  blocks: {},
  blocksMeta: {},
  entry: {},
  accountsDataSlice: [],
  commitment: CommitmentLevel.PROCESSED,
}

const main = async () => {
  const endpoint = process.env.GEYSER_ENDPOINT || 'http://localhost:10000'
  const token = process.env.X_TOKEN?.trim()
  const client = new GeyserClient(endpoint, token || undefined, undefined)

  await client.connect()
  const stream = await client.subscribe()

  stream.on('data', (data: any) => {
    if (data?.ping != undefined) {
      stream.write({ ping: { id: 1 } }, () => undefined)
      return
    }
    if (data?.pong != undefined) {
      return
    }
    if (data?.transaction != undefined) {
      const signature = data.transaction.transaction.signature
      const txSignature = bs58.encode(new Uint8Array(signature))

      // TODO: Add your trade logic here.
      console.log('tx:', txSignature)
    }
  })

  await new Promise<void>((resolve, reject) => {
    stream.write(request, (err: any) => {
      if (!err) {
        resolve()
      } else {
        console.error('Request error:', err)
        reject(err)
      }
    })
  })
}

void main()
```

If your endpoint requires authentication, set the `X_TOKEN` environment variable with your gRPC token.
Please note that the endpoint in the example is for demonstration purposes. Replace it with your actual endpoint.

### Shreds Client

For a working starter that includes latency checks, see
https://github.com/ValidatorsDAO/solana-stream/tree/main/client/shreds-ts.

Here's a minimal example:

```typescript
import {
  subscribeShreds,
  // decodeEntries,
} from '@validators-dao/solana-stream-sdk'
import 'dotenv/config'

const stream = subscribeShreds(process.env.SHREDS_ENDPOINT!, {
  onEntries: ({ slot, entries }) => {
    console.log('slot:', slot, 'bytes:', entries.length)

    // You can decode entries as needed
    // const decodedEntries = decodeEntries(entries)
  },
  onStatus: (status) => console.log(status),
  reconnect: true,
})

// Later: end the subscription.
// stream.close()
```

`onStatus` gets `{ state: 'connected' }` or `{ state: 'disconnected', reason, retryInMs }`. `reason` says why the stream ended or could not be opened, and `retryInMs` when the next attempt starts; without `retryInMs` the stream is over. `reconnect` is off by default. Shreds are not replayed: what was sent while the stream was down is lost. A stream that delivers nothing for 30 s counts as ended; with filters that match rarely, raise `idleTimeoutMs` or set it to `0`.

Ensure the environment variable `SHREDS_ENDPOINT` is set correctly.

### Decoding entries

```typescript
import { bs58, decodeEntries } from '@validators-dao/solana-stream-sdk'

for (const { transactions } of decodeEntries(entries)) {
  for (const { signatures, message } of transactions) {
    const { accountKeys, instructions } = message
    for (const { programIdIndex } of instructions) {
      console.log(
        bs58.encode(signatures[0]),
        bs58.encode(accountKeys[programIdIndex]),
      )
    }
  }
}
```

Keys, signatures and instruction data are `Uint8Array`. `config.priorityFee` of a v1 message is a `bigint`, which `JSON.stringify` does not take: convert it first. In a version `0` message, an index in `accounts` past the end of `accountKeys` points into the addresses that the lookup tables load, which are not part of the entry.

If you keep `decodeSolanaEntries`, skip the first element of these lists in what it returns: `signatures`, `accounts` and `data` in every version, and `accountKeys`, `instructions`, `addressTableLookups` and the index lists of a lookup in legacy and v0 messages. It is the encoded length, as an array.

## Features

- **Geyser Client**: Direct access to the Yellowstone gRPC client for real-time Solana data streaming
- **Shredstream Client**: Real-time entry streaming and decoding from Solana Shreds
- **TypeScript Types**: Comprehensive TypeScript types for all filter and subscription interfaces
- **Utilities**: Includes bs58 for Solana address and data encoding/decoding, gRPC utilities, and entry decoding functions
- **Full Type Safety**: Complete TypeScript support with detailed type definitions

## Exported Types and Utilities

### Geyser Client Types

- `GeyserClient`: Main client for connecting to Yellowstone gRPC streams.
- `CommitmentLevel`: Solana commitment levels (e.g., processed, confirmed, finalized).
- `SubscribeRequestFilterAccounts`: Filters for account subscriptions.
- `SubscribeRequestFilterTransactions`: Filters for transaction subscriptions.
- `SubscribeRequestFilterBlockFooter`: Filters for Alpenglow block footer subscriptions.
- `SubscribeRequestFilterBlocks`: Filters for block subscriptions.
- `SubscribeRequestFilterBlocksMeta`: Filters for block metadata subscriptions.
- `SubscribeRequestFilterSlots`: Filters for slot subscriptions.
- `SubscribeRequestFilterEntry`: Filters for entry subscriptions.
- `SubscribeRequestAccountsDataSlice`: Data slice configuration for account subscriptions.
- `bs58`: Base58 encoding/decoding utilities for Solana addresses and data.

### Shredstream Client

- `subscribeShreds(endpoint, options)`: Streams entries from a Shredstream gRPC endpoint (with automatic `zstd` / `gzip` decompression), ergonomic `filter` support, status callbacks, reconnecting and `close()`. Types: `SubscribeShredsOptions`, `ShredsRequest`, `ShredsUpdate`, `ShredsStatus`, `ShredsSubscription`.
- `subscribeShredsQuic(endpoint, options)`: Streams server-filtered transactions over ERPC Shreds QUIC (`erpc-shreds-quic-v1`, `1 tx = 1 QUIC Datagram`, `0 ms` Head-of-Line blocking). Types: `SubscribeShredsQuicOptions`, `ShredsQuicTransactionUpdate`, `ShredsQuicTxFormat`, `ShredsQuicDelivery`.
- `shredsFilter` / `toShredsRequest`: Ergonomic server-side filter builders (`shredsFilter.forAccounts([...])`, `shredsFilter.transactions({...})`) shared across `subscribeShreds` and `subscribeShredsQuic`. Types: `ShredsFilterInput`, `ShredsFilterShorthand`.
- `ShredsClient`: The native client, untyped. Its callback gets the update as a JSON string.
- `ShredsClientCommitmentLevel`: Solana commitment levels (e.g., processed, confirmed, finalized).

### Utility Exports

- `decodeEntries(data)`: Decodes raw Solana shred entry data into typed `DecodedEntry` objects.
- `decodeTransaction(rawTx)`: Decodes a single raw transaction (such as `tx.rawTx` from `subscribeShredsQuic`) into a typed `DecodedTransaction` (`legacy`, `v0`, or `v1`).
- `decodeSolanaEntries`: The native decoder's own output, untyped. Its lists can start with their encoded length ([above](#decoding-entries)).
- `classifyBlockMarker(payload)`: Returns the Alpenglow block marker kind (`'BlockFooter'`, `'BlockHeader'`, `'UpdateParent'`, `'GenesisCertificate'`, `'Unknown'`) of a raw `entries` payload, or `null` for an entry batch. Call it before `decodeEntries`, which decodes a marker as an empty list.

## Dependencies

- Yellowstone gRPC client: For gRPC streaming capabilities
- `bs58`: For base58 encoding/decoding
- `@validators-dao/solana-entry-decoder`: Utility for decoding Solana shred entries.
- `@validators-dao/solana-shreds-client`: Solana Shreds Client for Scale. (NAPI-RS)

## Server-Side Filtering & Shreds QUIC

Both `subscribeShreds` (gRPC) and `subscribeShredsQuic` (QUIC Datagrams, `0 ms` Head-of-Line blocking) accept ergonomic `filter` options or `shredsFilter` helpers to filter transactions on the load balancer before delivery:

```typescript
import {
  bs58,
  decodeEntries,
  decodeTransaction,
  shredsFilter,
  subscribeShreds,
  subscribeShredsQuic,
} from '@validators-dao/solana-stream-sdk'

const PUMP = '6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P'

// 1. Shredstream gRPC with server-side program / account filter and automatic zstd decompression:
const grpcSub = subscribeShreds('http://shreds-ams6-1.erpc.global', {
  filter: shredsFilter.forAccounts([PUMP]),
  reconnect: true,
  idleTimeoutMs: 0,
  onEntries: ({ slot, entries }) => {
    for (const entry of decodeEntries(entries)) {
      console.log('gRPC slot:', slot, 'txs:', entry.transactions.length)
    }
  },
})

// 2. Shreds QUIC (`1 tx = 1 UDP QUIC Datagram`, 0 ms HOL blocking):
const quicSub = subscribeShredsQuic('shreds-ams6-1.erpc.global:443', {
  filter: { accountInclude: [PUMP] },
  reconnect: true,
  idleTimeoutMs: 0,
  onTransaction: (tx) => {
    const decoded = decodeTransaction(tx.rawTx)
    console.log('QUIC slot:', tx.slot, 'sig:', bs58.encode(decoded.signatures[0]))
  },
})
```

Raise `idleTimeoutMs` or set `idleTimeoutMs: 0` when watching low-frequency addresses. Because Shreds arrive before execution, `commitment` must be omitted or `'Processed'`; check post-execution `meta.err` via Geyser gRPC when needed.

## Repository

This package is part of the [Solana Stream](https://github.com/ValidatorsDAO/solana-stream) monorepo.

## Support

Report SDK bugs and suggestions through [GitHub Issues](https://github.com/ValidatorsDAO/solana-stream/issues). For ERPC account or endpoint support, use the support section of the [ERPC Web Dashboard](https://dashboard.erpc.global/en).

## License

The package is available as open source under the terms of the
[Apache-2.0 License](https://www.apache.org/licenses/LICENSE-2.0).

## Code of Conduct

Everyone interacting in the Validators DAO project’s codebases, issue trackers, chat rooms
and mailing lists is expected to follow the
[code of conduct](https://github.com/ValidatorsDAO/solana-stream/blob/main/CODE_OF_CONDUCT.md).
