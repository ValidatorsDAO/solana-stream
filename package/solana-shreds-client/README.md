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

# @validators-dao/solana-shreds-client

Solana Shreds Client for Scale.

<a href="https://solana.com/">
  <img src="https://storage.slv.dev/PoweredBySolana.svg" alt="Powered By Solana" width="200px" height="95px">
</a>

## Why Rust?

TypeScript alone cannot decode Solana shreds effectively. Therefore, Rust is utilized for efficient decoding, converting the data into JSON format suitable for handling in TypeScript environments.

## Leveraging NAPI instead of WASM

This utility leverages **NAPI (Node-API)** instead of WebAssembly (WASM) to decode Solana shred entry data, providing significant practical advantages.

Node-API - Node.js: https://nodejs.org/api/n-api.html#node-api

### Benefits of Using NAPI:

- **Performance**: NAPI delivers near-native performance by directly interfacing with Rust code through bindings, minimizing overhead compared to WebAssembly.

- **Seamless Integration**: NAPI simplifies the interoperation between Node.js and Rust, enabling straightforward calls and efficient memory management without extensive tooling or additional complexity.

- **Memory Efficiency**: Efficient memory handling with NAPI significantly reduces risks associated with memory leaks or unnecessary garbage collection, common pitfalls when using WASM.

- **Enhanced Debugging and Maintainability**: Debugging native modules built with NAPI offers clearer stack traces and robust debugging capabilities, overcoming the opaque debugging difficulties often encountered with WASM.

- **Wide Compatibility**: Modules built with NAPI are natively compatible across various Node.js versions without requiring extra compilation steps or environment-specific adjustments.

## Installation

```bash
npm install @validators-dao/solana-shreds-client
```

Or using pnpm:

```bash
pnpm add @validators-dao/solana-shreds-client
```

## Usage

### Direct Usage (Node.js ES Modules)

To directly import this package, you'll need to use the Node.js `require` function:

```typescript
import { createRequire } from 'node:module'
const require = createRequire(import.meta.url)
const { ShredsClient } = require('@validators-dao/solana-shreds-client')
```

### Recommended Usage

For TypeScript projects, it's recommended to import directly from [Solana Stream SDK](https://www.npmjs.com/package/@validators-dao/solana-stream-sdk), which exports the decoder in a more convenient way:

```bash
pnpm add @validators-dao/solana-stream-sdk
```

```typescript
import { ShredsClient } from '@validators-dao/solana-stream-sdk'
```

### Knowing when the stream stops

From 2.1.0, which the TypeScript SDK installs from 4.2.0 on.

Pass a status callback, and options if you want it to subscribe again:

```typescript
const stream = new ShredsClient(endpoint).subscribeEntries(
  JSON.stringify(request),
  (error, json) => {
    if (json) console.log('slot:', JSON.parse(json).slot)
  },
  ({ state, reason, retryInMs }) => console.log(state, reason, retryInMs),
  { reconnect: true },
)

// Later: end the subscription.
stream.close()
```

- `state` is `connected` or `disconnected`. With `disconnected`, `reason` says why, and `retryInMs` when the next subscription starts; without `retryInMs` the stream is over.
- `reconnect` (default `false`) subscribes again after 200 ms, doubling up to 10 s. Shreds are not replayed: what was sent in between is lost.
- `idleTimeoutMs` (default 30000) ends a stream that delivers nothing for this long. Use `0`, which turns it off, or a higher value with filters that match rarely. With `0`, a server that does not answer still ends the attempt after 30 s.
- The two callbacks have a queue each: a status can arrive before or after the entries around it.

Without the last two arguments, a stream that ends only writes a line to stderr, and nothing subscribes again.

### The bytes instead of JSON

From 2.2.0. `subscribeEntriesBinary` takes the same arguments as `subscribeEntries`. Its callback gets `{ slot, entries }`, where `entries` is a `Uint8Array` with the bytes that arrived. `decodeEntries` is in the TypeScript SDK from 4.2.0:

```typescript
import { decodeEntries } from '@validators-dao/solana-stream-sdk'

const stream = new ShredsClient(endpoint).subscribeEntriesBinary(
  JSON.stringify(request),
  (error, update) => {
    if (update) console.log(update.slot, decodeEntries(update.entries))
  },
)
```

`subscribeEntries` writes every byte as a number into a text, which your application then parses. For a message of 30 KB that is most of the work ([numbers](https://github.com/ValidatorsDAO/solana-stream/blob/main/docs/performance.md#shreds-native-callback)).

You can find comprehensive usage examples [here](https://github.com/ValidatorsDAO/solana-stream/tree/main/client/shreds-ts).

### Geyser streams

From 2.3.0. `GeyserConnection` is what the TypeScript SDK reads Yellowstone gRPC with, from 4.4.0 on. In an application, use `GeyserClient` of the SDK.

A `read()` returns every update that has arrived since the last one, up to about 64 KiB, and does not wait for more. The official Node.js client goes from JavaScript to Rust and back for each update. For transactions, that takes many times longer than decoding them.

```typescript
const connection = await GeyserConnection.connect(endpoint, token)
const stream = await connection.subscribe(request) // an encoded SubscribeRequest

for (let batch; (batch = await stream.read()); ) {
  // batch.updates has encoded updates, each with its length in front (u32, little-endian).
}
```

### Shreds QUIC streams

From 2.4.0. `ShredsQuicNativeClient` connects over UDP port 443 (`erpc-shreds-quic-v1`, TLS 1.3) and delivers each server-filtered Solana transaction's raw wire bytes as a `Uint8Array` (`rawTx`) without extra intermediate heap allocations or TCP head-of-line blocking. In an application, call `subscribeShredsQuic` from `@validators-dao/solana-stream-sdk` 4.5.0 or later.

## Building for local development

From the repository root, install the workspace packages and build for the
current host. Linux and macOS binaries are supported on x64 and ARM64.

```bash
pnpm install --frozen-lockfile
cd package/solana-shreds-client
pnpm build:host
node bench/stream.cjs ./dist 256 64 8
```

For a portable release including Linux ARM64, use the four-platform workflow
described below. The local Zig cross-build script can reject Rust 1.99's
Cortex-A53 linker flag on ARM64. Windows users can run the Linux build in WSL2.

## Repository

This utility is part of the [Solana Stream Monorepo](https://github.com/ValidatorsDAO/solana-stream).

## Support

Report SDK bugs and suggestions through [GitHub Issues](https://github.com/ValidatorsDAO/solana-stream/issues). For ERPC account or endpoint support, use the support section of the [ERPC Web Dashboard](https://dashboard.erpc.global/en).

## License

Apache-2.0 License. Refer to the [license document](https://www.apache.org/licenses/LICENSE-2.0).

## Code of Conduct

All contributors must adhere to our [Contributor Covenant](https://github.com/ValidatorsDAO/solana-stream/blob/main/CODE_OF_CONDUCT.md).

## Preparing a release tarball

The addon is built from the `Cargo.lock` in this folder, with `--locked`, and CI checks what is
in it with `cargo deny`. It started as a copy of the lockfile of the workspace. To move a
dependency, run `cargo update -p <crate>` here and commit the lockfile. A change of the version or
the dependencies of `crate/solana-stream-sdk` needs `cargo update -p solana-stream-sdk` here too.

Run the **Native Shreds package** workflow manually on the candidate commit.
Each Linux and macOS runner builds and loads its own packed addon on Node 24.
Linux release binaries target glibc 2.17: the workflow builds them in the
manylinux2014 container of each architecture. The assembly job compares the generated JS loaders and types,
combines the four binaries, and opens a loopback gRPC stream through the
combined npm tarball. Download the `shreds-npm-tarball` artifact for release.
Keep the separate `shreds-build-dependencies` artifact from the same run. Its
`npm-tarball.sha256` identifies that exact tarball. Each platform directory
includes the standalone Cargo.lock, target-specific normal and build dependency
tree with active features, Rust compiler information, and the SHA-256 of the
tested binary. The assembly job compares each digest with the file extracted
from the final tarball. These records describe the Cargo build inputs. Native
system libraries and symbol-level link analysis are outside their scope.
Then run the **Release** workflow for `@validators-dao/solana-shreds-client` on
the same commit, with the number of that run. It publishes that exact tarball.
Publish the native package before raising the version that the TypeScript SDK
depends on. [Native package workflow](https://github.com/ValidatorsDAO/solana-stream/actions/workflows/native-shreds.yml)
