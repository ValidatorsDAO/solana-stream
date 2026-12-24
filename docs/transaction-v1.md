# Transaction v1 migration

## Agave 4.5 and SIMD-0596

The v4.5 CLI creates v1 transactions by default. On standard Agave banks,
SIMD-0596 raises the v1 lock limit from 64 to 96 when the bank activates
`8ZVMrzG6pPBREHMbHNyrErKJsXA7b1vg9e1iycSooCeY`. The limit includes the
payer, programs, and all other addresses. Legacy and v0 retain 64. Every v1
transaction still has to fit in 4,096 bytes. The SDK decodes observations and
leaves admission decisions to the bank.
[Activation update](https://www.anza.xyz/blog/solana-mainnet-activation-update-agave-v4-5) ·
[SIMD-0596](https://github.com/solana-foundation/solana-improvement-documents/blob/main/proposals/0596-increase-txv1-account-lock-limit-to-96.md) ·
[Agave bank limits](https://github.com/anza-xyz/agave/blob/a114a93bab6db80ac7964ee8c73af5859f0d26aa/runtime/src/bank.rs#L3884-L3903)

On 2026-12-02, finalized `getAccountInfo` for the gate returned `null` on
mainnet-beta at slot 476473811 (RPC 4.4.2), testnet at 471296027 (4.4.2),
and devnet at 528580231 (4.5.0-beta.0). Check the feature account on the
target cluster for current activation.

### Signed transaction checks

Local tests used the official Darwin arm64 `solana-test-validator` binaries
and one signed System Program transfer per row, with the highest-index key as
the program. `simulateTransaction` used the local bank's recent blockhash,
a genesis-funded payer, and signature verification. The inactive RC node
used `--deactivate-feature` with the gate above.

| Static keys | Tx bytes | 4.4.2 | 4.5.0-rc.1 inactive | 4.5.0-rc.1 active |
| ---: | ---: | --- | --- | --- |
| 64 | 2,241 | Success | Success | Success |
| 65 | 2,274 | Sanitize failure | TooManyAccountLocks | Success |
| 96 | 3,297 | Sanitize failure | TooManyAccountLocks | Success |
| 97 | 3,330 | Sanitize failure | Sanitize failure | Sanitize failure |

All four are representable on the wire. The Rust Shreds entry decoder, UDP
reassembly, program and authority watches, and Node native entry decoder are
tested at all four sizes, including the boundary input rejected by every bank.
The released native decoder 2.5.0 also passed on Node 24, Darwin arm64.
The Rust SDK's public message and transaction types remain on 5.x. Calling
their v1 sanitization API, including through
`VersionedTransaction::verify_and_hash_message`, applies its 64-address maximum.
The boundary tests verify the Ed25519 signature over the serialized message
independently. Use a
validator with the target bank feature set to assess execution validity.

### Yellowstone wire compatibility

| Component | SDK / earlier server | Agave 4.5 release candidate |
| --- | --- | --- |
| Validator / Yellowstone server | 4.4.2 / 17.0.3 | 4.5.0-rc.1 / 18.0.0-rc5 |
| Yellowstone Rust client / proto in server tag | 17.0.0 / 14.0.1 | 17.0.0 / 15.0.0-rc1 |
| Node client version in server tag | 10.0.0 | 10.0.0 |
| Entry / message / transaction in SDK lockfile vs RC | 4.4.2 / 5.1.0 / 5.1.0 | 4.5.0-rc.1 / 6.0.0 / 6.0.0 |

Rust SDK 5.2.1 pins the Agave 4.4.2 stable patch. Rust SDK 5.2.0
was built with 4.4.1. The upstream patch kept the Entry and shred wire
implementations and the companion message and transaction majors. The UDP
differential suite uses `solana-ledger` 4.4.2 as a development dependency.
The signed 4.4.2 and 4.5-rc.1 captures still exercise the receiver across the
rollout. Projects with their own exact Agave pins should align them when
upgrading the SDK. [Tagged upstream changes](https://github.com/anza-xyz/agave/compare/v4.4.1...v4.4.2)

The two server schemas differ in two additions. Older clients skip optional
`SubscribeUpdateAccountInfo.txn_index` (field 9). Reward type 7
(`BlockRevenueSharing`) survives binary decoding as a number. Rust callers can
read the raw `Reward.reward_type` value when the generated enum has no
corresponding variant. The Node 10
protobuf JSON helper renders it as `UNRECOGNIZED`. Applications needing
those named fields will need a client built with the new schema. The SDK
retains its released client dependencies and public Solana types.
[Yellowstone schema comparison](https://github.com/rpcpool/yellowstone-grpc/compare/dea99a2ef5d1cac18ad75a3bd52b48b6a000bd40...eed7b3cec0396a5bc0d59771079fad7564c0d493) ·
[Agave RC dependencies](https://github.com/anza-xyz/agave/blob/a114a93bab6db80ac7964ee8c73af5859f0d26aa/Cargo.toml)

The upstream Rust client exposes a separate `subscribe_gossip` stream. SDK
samples subscribe to transaction, slot and account updates and have no
contact-info consumer. Applications subscribing to gossip can coalesce
unchanged contact values per node while processing removals, snapshots and
sequence revisions. SDK transaction and slot streams retain their existing
reconnect/replay semantics. Availability of `SubscribeDeshred` depends on the
provider. Endpoint verification and test evidence are tracked in
[the compatibility PR](https://github.com/ValidatorsDAO/solana-stream/pull/145).
The TypeScript SDK 4.1.0 and the Rust 5.0.0 transport helpers set both receive
windows to 16 MiB. npm 4.0.0 requires explicit channel options for that profile.

## Released

Rust SDK 2.0.0 (crates.io `solana-stream-sdk`), Node.js SDK/client 2.0.0
(`@validators-dao/solana-stream-sdk`, `@validators-dao/solana-shreds-client`) and
the Node.js entry decoder 2.5.0 (`@validators-dao/solana-entry-decoder`) were
published on 2026-09-17. Transaction v1 has been live on Solana mainnet since
epoch 1035 (2026-09-15); update to these versions to decode it.

Solana Transaction v1 changes the transaction wire layout. Its version prefix is
at the beginning of the transaction and signatures follow the message. A legacy
bincode/serde transaction decoder can report EOF, compact-length overflow or an
apparently invalid message version when given valid v1 data.

Use the current Agave wire schema for all transaction versions. Merely upgrading
bincode or continuing to use an older `solana-entry` does not add v1 support.

## Rust

Build this release with Rust 1.96.1, matching the Agave 4.2.2 toolchain.

```toml
solana-stream-sdk = "2.0.0"
```

For a gRPC-only client, disable the optional UDP reconstruction dependencies:

```toml
solana-stream-sdk = { version = "2.0.0", default-features = false }
```

Replace calls to `bincode::deserialize::<Vec<Entry>>` with:

```rust
let entries = solana_stream_sdk::decode_entries(&slot_entry.entries)?;
for entry in entries {
    for transaction in entry.transactions {
        // Handle legacy, v0 and v1 messages, including v1 transaction config.
        println!("{:?}", transaction.message);
    }
}
```

`Entry` and `VersionedTransaction` are re-exported by this SDK. Version 2 moves
the Rust public types to the Agave 4.2.2-compatible modular Solana crates; callers
must update any direct type dependencies and exhaustive message matches.
UDP and gRPC use the same entry decoder. The UDP receiver and reconstruction
helpers remain available with the default `udp` feature.

Decoding does not establish signature validity, confirmation, or finality.

## Node.js

Upgrade the native `@validators-dao/solana-entry-decoder` along with
`@validators-dao/solana-stream-sdk`. The `decodeSolanaEntries(Buffer)` entry point
is unchanged. Entry JSON retains `num_hashes`, `hash`, and `transactions`, and
v1 messages include their transaction configuration.

When present, a v1 message's `config.priorityFee` is a decimal string, including
`"0"`. This preserves all 64-bit lamport values without JavaScript number
rounding. Use `BigInt` for exact arithmetic; an unspecified priority fee remains
`null` in the native decoder's JSON, distinct from an explicit `"0"`.
From SDK 4.2, `decodeEntries` returns the fee as a `bigint`.

The Geyser dependencies also move to Rust client 13.5/protobuf 12.7 and Node.js
client 7.0.1. These preserve the optional v1 transaction configuration, including
an empty configuration whose presence distinguishes v1 from v0.

Use matching published platform artifacts for your operating system and CPU;
a JavaScript-only package update cannot replace an older native decoder.

### Building Linux native addons from source

For the Shreds client, run the **Native Shreds package** workflow on the candidate
commit to prepare the four-platform release tarball. The GNU ARM64 distribution
build uses native GNU ld with glibc 2.17 to retain Rust 1.99's Cortex-A53 linker
workaround. The local ARM64 Zig build can reject that flag.
[Shreds package and release instructions](../package/solana-shreds-client/README.md#preparing-a-release-tarball)

For a host-native build of either addon, run `pnpm install --frozen-lockfile`
at the repository root, then `pnpm exec napi build --platform --release dist`
inside its package directory. The Linux x64 cross-build script uses Zig 0.15.2
and the `x86_64-unknown-linux-gnu` Rust target. It builds host tools such as
`protoc` with `HOST_CC` and `HOST_CXX` when cross-compiling.

## Provider independence

The SDK connects to the endpoint supplied by the caller and generates its gRPC
types from protobuf definitions checked into this repository. It does not
require a Jito Block Engine connection, Jito authentication service, Jito proxy
binary, or a dependency fetched from a Jito Git repository.

The existing `shredstream` protobuf package, `ShredstreamProxy.SubscribeEntries`
method and field numbers remain compatible with existing endpoints. Protocol
compatibility does not require using any particular upstream provider.

This SDK contains client-side streaming and decoding support. It does not
publish or include a provider's private forwarding service.

## References

- [SIMD-0385: Transaction v1](https://github.com/solana-foundation/solana-improvement-documents/blob/main/proposals/0385-transaction-v1.md)
- [Agave Entry 4.2.2](https://docs.rs/solana-entry/4.2.2/solana_entry/entry/struct.Entry.html)
