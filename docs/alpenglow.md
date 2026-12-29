# Alpenglow migration

## When

Alpenglow has been active on Solana mainnet-beta since epoch 1064 (2026-10-21). The changes
below apply from the first Alpenglow slot. To check a cluster, `getAgGenesisCert` returns
a non-null value once Alpenglow is active there.

Rust SDK 3.0.0 (crates.io `solana-stream-sdk`) and Node.js SDK 3.0.0
(`@validators-dao/solana-stream-sdk`) are the releases that handle them.

## Entry streams carry block markers

A deshredded payload is either an entry batch or a block marker. A marker payload
has an entry count of 0 followed by a V1 marker: `BlockHeader`, `BlockFooter`,
`UpdateParent` or `GenesisCertificate`. The wire layout is `BlockComponent` /
`VersionedBlockMarker` / `BlockMarkerV1` in `solana-entry`
(`block_component.rs`).

In 2.0.0 such a payload decoded as 0 entries without an error: `decode_entries`
returns `Ok` with an empty vector for `UpdateParent` and `BlockFooter` bytes. A 2.0.0
client therefore does not crash, but it cannot see markers.

### UDP shreds (Rust)

Use `deshred_shreds_to_component` instead of `deshred_shreds_to_entries`. It returns a
`BlockComponentPayload`. The marker types come from `solana-entry`; the SDK re-exports
that crate as `solana_stream_sdk::solana_entry` (the same 4.2.2 the SDK decodes with),
so your `Cargo.toml` needs no `solana-entry` line:

```rust
use solana_stream_sdk::shreds_udp::ShredReadyBatch;
use solana_stream_sdk::solana_entry::block_component::{
    VersionedBlockMarker, VersionedUpdateParent,
};
use solana_stream_sdk::{deshred_shreds_to_component, BlockComponentPayload, BlockMarkerKind};

fn handle(ready: &ShredReadyBatch) {
    match deshred_shreds_to_component(&ready.shreds) {
        Ok(BlockComponentPayload::Entries(entries)) => {
            // Transactions, as before. An empty vector is the empty entry batch.
            let _ = entries;
        }
        Ok(BlockComponentPayload::BlockMarker { kind, marker }) => {
            if kind == BlockMarkerKind::UpdateParent {
                if let Some(VersionedBlockMarker::V1(marker)) = &marker {
                    if let Some(VersionedUpdateParent::V1(update)) = marker.as_update_parent() {
                        println!("slot {} moved to parent {}", ready.key.slot, update.new_parent_slot);
                    }
                }
            }
        }
        Err(error) => {
            // The shreds did not deshred, or an entry batch did not decode.
            let _ = error;
        }
    }
}
```

- `BlockMarkerKind` is `BlockFooter`, `BlockHeader`, `UpdateParent`,
  `GenesisCertificate` or `Unknown`. It is `#[non_exhaustive]`: a `match` on it needs a
  wildcard arm, so a kind added later does not break your build. `Unknown` is a zero
  entry count followed by bytes that are not a V1 marker, or a V1 marker with a variant
  this SDK does not know.
  A caller that guessed where a segment starts (a mid-batch slice can begin with zero
  bytes) must not rely on the result at all: neither `Unknown` nor `Some(kind)` proves
  that the slice is a marker, because zero padding after the declared length is accepted
  and a slice that begins in the middle of a batch can look like a marker. The SDK's own
  `SlotDataBatch` does not guess where a segment starts.
- `marker` is `None` when the marker body does not decode, and always for `Unknown`.
- `classify_block_marker(&[u8]) -> Option<BlockMarkerKind>` and
  `decode_block_component(&[u8])` work on the deshredded bytes directly. `None` from
  `classify_block_marker` means an entry batch, including the empty batch `[0u8; 8]`.
- `deshred_shreds_to_entries` keeps its signature and returns an empty vector for a
  marker payload. It returns the same empty vector for an empty entry batch and for an
  `Unknown` payload, so it cannot tell the three apart; use `deshred_shreds_to_component`
  when that matters.
- `run_shreds_udp` counts markers per kind (`ShredMetrics::block_marker_count(kind)`),
  logs them (an `UpdateParent` marker with its new parent slot) and keeps them out of
  the entry path. It emits no watch events for a marker. The sample clients `shreds-udp-rs` and `generic_logger` log the marker
  kind.

### Shredstream gRPC

The gRPC client is unchanged. `decode_entries` (Rust) and `decodeEntries`
(Node.js, from SDK 4.2) are the entry decoders for the `entries` bytes; treat a frame that decodes to
0 entries as a frame without transactions. `decode_block_component` takes the same byte
slice as `decode_entries` if you need the marker kind.

In Node.js, `decodeEntries` returns `[]` for a marker. When the `entries`
bytes come from a Shredstream provider, call `classifyBlockMarker` first:

```ts
import { classifyBlockMarker, decodeEntries } from '@validators-dao/solana-stream-sdk'

const bytes = new Uint8Array(entries)
const marker = classifyBlockMarker(bytes) // null for an entry batch
if (marker === null) {
  const decoded = decodeEntries(bytes)
} else {
  // 'BlockFooter' | 'BlockHeader' | 'UpdateParent' | 'GenesisCertificate' | 'Unknown'
}
```

`classifyBlockMarker` is plain TypeScript (it does not load the native decoder) and
follows the same rules as Rust's `classify_block_marker`, including zero padding after
the declared marker length.

On providers that support server-side filtering on `SubscribeEntries` (such as ERPC Shredstream gRPC), `ShredstreamClient` (Rust) and `subscribeShreds` / `ShredsClient` (Node.js) accept pre-execution address filters (`transactions` with `accountInclude`, `accountExclude`, `accountRequired`, or `signature`, and `accounts` with static `account` keys via `ShredsFilter` / `shredsFilter`) and automatically decompress `zstd`- and `gzip`-encoded entry frames. When a server-side filter is active, frames without matching transactions (including zero-entry block markers) are omitted on the server.

## UpdateParent

An `UpdateParent` marker means the leader restarted the slot on a new parent. Entries of
that slot received before the marker belong to the abandoned bank and must not be
treated as part of the block. The SDK does not retract entries it has already returned;
it reports the marker and the caller decides.

- UDP: on `BlockMarkerKind::UpdateParent` for slot S, discard what you derived from
  slot S so far.
- Geyser: set `include_update_parent` on the entry filter and handle
  `EntryUpdateParent`. In `geyser.proto` 14.0.1, `SubscribeUpdateEntryUpdateParent`
  "Invalidates entries for cleared_bank_id, including entries that arrive after this
  update"; the replacement bank id is reported by the `CreatedBank` slot update. Join
  updates on `(slot, bank_id)`.
- Geyser deshred stream: `include_update_parent` on the deshred transactions filter adds
  `SubscribeUpdateDeshredUpdateParent` updates, which precede the transactions from the
  data set at the `UpdateParent` FEC-set boundary.

Agave produces `UpdateParent` from version 4.4. Mainnet is planned to run 4.4 in
November 2026.

## Vote transactions and ticks

Alpenglow votes are not vote transactions in blocks. Vote-transaction counts and
vote-based filters drop to zero.

Ticks are gone from blocks as well. Code that counts ticks, or counts entries per block,
sees different numbers than before.

## Block footer over Geyser

Subscribe with a `block_footer` filter (`include_certificates`). The server sends
`SubscribeUpdateBlockFooter` as its own update: `slot`, `bank_id`, `bank_hash`,
`block_producer_time_nanos`, `block_user_agent` and, when `include_certificates` is set,
the certificates. It does not wait for the block it belongs to; join it with other
per-block updates on `(slot, bank_id)`.

Rust:

```rust
use solana_stream_sdk::{
    GeyserSubscribeRequest, GeyserSubscribeRequestFilterBlockFooter,
    GeyserSubscribeRequestFilterEntry,
};

let request = GeyserSubscribeRequest {
    entry: [(
        "entries".to_string(),
        GeyserSubscribeRequestFilterEntry {
            include_update_parent: Some(true),
        },
    )]
    .into(),
    block_footer: [(
        "footer".to_string(),
        GeyserSubscribeRequestFilterBlockFooter {
            include_certificates: Some(true),
        },
    )]
    .into(),
    ..Default::default()
};
```

Node.js:

```ts
stream.write({
  accounts: {},
  slots: {},
  transactions: {},
  transactionsStatus: {},
  blocks: {},
  blocksMeta: {},
  entry: { entries: { includeUpdateParent: true } },
  blockFooter: { footer: { includeCertificates: true } },
  accountsDataSlice: [],
})
```

## Bank ids

A Geyser `bank_id` is a number each node assigns itself. Do not compare it with a
`bank_id` from another node or another connection. Join the updates of one block on
`(slot, bank_id)`; to match blocks across connections, compare the blockhash.

## Yellowstone gRPC 17 (Agave 4.4)

Geyser servers on Agave 4.4 run `yellowstone-grpc-geyser` 17.0.0. Its `geyser.proto` is
the one SDK 3.0.0 already uses (`yellowstone-grpc-proto` 14.0.1), so clients connect
without changes. Four behaviours change (16.2.0 and 17.0.0 in the
[Yellowstone changelog](https://github.com/rpcpool/yellowstone-grpc/blob/master/CHANGELOG.md)):

- **Only the first request of a stream replays.** `from_slot` (`fromSlot`) is honoured
  on the first `SubscribeRequest` of a stream that asks for something. A request written
  later to the same stream, for example to change filters, is applied, but its
  `from_slot` is ignored; open a new stream to replay. The empty request `subscribe()`
  sends first and pings do not count, so `subscribe()` followed by a request with
  `from_slot` still replays. The sample runners (`client/geyser-rs`,
  `client/geyser-ts`) open a new stream on every reconnect and send `from_slot` in its
  first request, so their gap recovery keeps working.
- **Commitment statuses follow the content.** At `confirmed` and `finalized`, a bank's
  slot statuses arrive after its accounts, transactions, entries and block meta, in the
  order Processed, Confirmed, Finalized. They used to arrive first. Code that created
  per-slot state on the status update must create it on the first content update
  instead; the status now marks the bank as complete.
- **`CreatedBank` arrives once, with the content.** At `confirmed` and `finalized`, the
  `CreatedBank` status of a bank arrives once together with the bank's content, not
  when the bank was created.
- **An oversized request ends the stream with `RESOURCE_EXHAUSTED`.** A `Subscribe` or
  `SubscribeDeshred` request larger than the server's `max_decoding_message_size` ends
  the stream with `RESOURCE_EXHAUSTED` and a message that names the limit (and the
  request size, when the request is not compressed). Before 17.0.0 the stream closed
  without a status. Reconnecting sends the same request and is rejected again, so the
  sample runners stop and report the server's message instead of retrying: Rust
  `run_geyser_stream` returns the error and the binary exits with status 1, TypeScript
  `runGeyser` throws. Send a smaller request (fewer accounts, owners or filters), or
  split it across connections.

## Reconnecting with bank recovery (Rust)

> SDK 4.0 moves to `yellowstone-grpc-client` 17.0.0, which replaces this API:
> `ReconnectEvent::Disconnected` with the banks to discard instead of `DiscardBanks`, at
> any commitment and with `from_slot` allowed. See the
> [4.0 migration guide](migration-v4.md). This section describes SDK 3.0 (client 15.0.0).

`GeyserGrpcClient::subscribe_with_reconnect` of the re-exported `yellowstone-grpc-client`
15.0.0 (`solana_stream_sdk::GeyserGrpcClient`) is the Rust counterpart of the Node.js
`GeyserClient.subscribeWithReconnect`. Its stream yields `ReconnectEvent::Update` and
`ReconnectEvent::DiscardBanks`. Apply a `DiscardBanks` by removing the state you kept for
the listed banks; the replacement updates follow it. `subscribe` and
`subscribe_with_request` do not reconnect (see Breaking changes). The request must use
processed commitment (leave `commitment` unset) and must not set `from_slot`, and the
client must not ask for a startup snapshot (leave `GeyserGrpcBuilder::set_x_request_snapshot`
at its default `false`). A non-processed commitment or a startup snapshot makes
`subscribe_with_reconnect` return a `failed_precondition` status ("bank replay requires
processed commitment without startup snapshots"); `from_slot` is rejected with a
`failed_precondition` status as well. Configure the retry backoff with
`GeyserGrpcBuilder::set_reconnect_config` before `connect()`.

```rust
use futures::StreamExt;
use solana_stream_sdk::yellowstone_grpc_client::ReconnectEvent;
use solana_stream_sdk::{
    GeyserGrpcClient, GeyserSubscribeRequest, GeyserSubscribeRequestFilterEntry,
};

async fn run(endpoint: String) -> Result<(), Box<dyn std::error::Error>> {
    let mut client = GeyserGrpcClient::build_from_shared(endpoint)?.connect().await?;
    let request = GeyserSubscribeRequest {
        entry: [(
            "entries".to_string(),
            GeyserSubscribeRequestFilterEntry {
                include_update_parent: Some(true),
            },
        )]
        .into(),
        ..Default::default()
    };
    let (_sink, mut stream) = client.subscribe_with_reconnect(Some(request)).await?;

    while let Some(event) = stream.next().await {
        match event? {
            ReconnectEvent::Update { generation, update } => {
                // A normal update; `generation` is the reconnect count of its connection.
                let _ = (generation, update);
            }
            ReconnectEvent::DiscardBanks { banks, .. } => {
                // Drop what you derived from `banks`; the replacement updates follow.
                let _ = banks;
            }
        }
    }
    Ok(())
}
```

## Breaking changes

### Rust

- `GeyserSubscribeRequest` has a new `block_footer` field,
  `GeyserSubscribeRequestFilterEntry` has a new `include_update_parent` field and
  `GeyserSubscribeRequestFilterDeshredTransactions` has a new `include_update_parent`
  field. Struct literals that list every field need the new field or
  `..Default::default()`.
- `GeyserUpdateOneof` has the new variants `BlockFooter` and `EntryUpdateParent`.
  Exhaustive matches need arms.
- `use solana_stream_sdk::*` together with a direct dependency on another major version
  of `solana-entry` (for example 3.x) makes a `use solana_entry::...` declaration
  ambiguous (error E0659), because the glob now brings the SDK's own `solana_entry` into
  scope. Use `solana_stream_sdk::solana_entry` or explicit imports instead of the glob.
- `bank_id` fields on the slot, account, transaction, transaction status, entry, block
  and block meta updates.
- The re-exported `yellowstone-grpc-client` moves from 13.5.0 to 15.0.0 and
  `yellowstone-grpc-proto` from 12.7.0 to 14.0.1.
- `subscribe` and `subscribe_with_request` no longer reconnect, even when
  `GeyserGrpcBuilder::set_reconnect_config` is set. In 13.5.0 that setting made them
  reconnect automatically. In 15.0.0 it still compiles, but the stream ends at the first
  disconnect and does not come back, so the compiler gives no warning. For automatic
  reconnection use `subscribe_with_reconnect` (see
  [Reconnecting with bank recovery](#reconnecting-with-bank-recovery-rust)), or write
  your own reconnect loop around `subscribe`.
- New re-exports: `GeyserSubscribeRequestFilterBlockFooter`, `GeyserUpdateBlockFooter`,
  `GeyserUpdateEntryUpdateParent`, `GeyserSubscribeUpdateDeshredUpdateParent` and the
  `solana_entry` crate (`solana_stream_sdk::solana_entry`).
- Unchanged: the Solana crates stay at 4.2.2 (`solana-entry` 4.2.2 already contains
  `block_component`) and the toolchain stays at Rust 1.96.1.

### Node.js

`@validators-dao/solana-stream-sdk` 3.0.0 depends on `@triton-one/yellowstone-grpc`
9.0.0 (it was 7.0.1) and exports `SubscribeRequestFilterBlockFooter`. The SDK exports the
`Client` of that package as `GeyserClient`.

- `ReconnectOptions` is `{ backoff? }` only; `enabled`, `slotRetention` and `policy`
  are removed. Passing the 7.0.1 style options (for example `{ enabled: true }`) to the
  `GeyserClient` constructor makes `connect()` throw `reconnect.enabled, policy, and
  slotRetention are unsupported; use subscribeWithReconnect() with backoff options only`
  instead of ignoring them.
- `SubscribeRequest.blockFooter` is a required map in the TypeScript type
  (`blockFooter: {}`). Calling `SubscribeRequest.encode(request)` yourself with a request
  that has no `blockFooter` throws (`Cannot convert undefined or null to object`).
  `stream.write(request)` fills missing fields before it encodes, so it is not affected.
- New `GeyserClient.subscribeWithReconnect`. Its stream emits `ReconnectEvent` values, which
  are either `{ type: "Update", generation, update }` or
  `{ type: "DiscardBanks", banks, reason, replacement, winners }`. Apply `DiscardBanks`
  before the replacement updates that follow it.
- The stream classes now extend a shared `SubscriptionDuplexStream` base class, and
  `on("data", listener)` is typed with the update type.
- `SubscribeUpdate` has the new `blockFooter` and `entryUpdateParent` fields.

## Versions

| Package | Version | Change |
| --- | --- | --- |
| crates.io `solana-stream-sdk` | 3.0.0 | Block markers, Yellowstone 15.0.0 / 14.0.1 |
| npm `@validators-dao/solana-stream-sdk` | 3.0.0 | `@triton-one/yellowstone-grpc` 9.0.0 |
| npm `@validators-dao/solana-entry-decoder` | 2.5.0 | Unchanged, not republished |
| npm `@validators-dao/solana-shreds-client` | 2.0.0 | Unchanged, not republished |
