# Migrating to 6.0

6.0 moves the Rust SDK to the Agave 4.5.2 crates. The SDK's own functions and types keep
their names and what they do. What can stop your build, or change an answer, is in the
Solana types the SDK hands you.

| | 5.2 | 6.0 |
|---|---|---|
| Rust | 1.98.1 or later | **1.99.1 or later** (what `solana-entry` 4.5.2 requires) |
| `solana-entry`, `solana-rpc-client` | 4.4.2 | 4.5.2 |
| `solana-message`, `solana-transaction` | 5.x | 6.x |
| `solana-hash` | 4.6 | 4.7 |
| `wincode` | 0.6.1 | 0.6.3 |

```toml
[dependencies]
solana-stream-sdk = "6.0.0"
```

If you do not name Solana types yourself, install Rust 1.99.1 (`rustup update stable`, or
`rust-toolchain.toml`) and change the version.

## If your code names Solana types

`Entry`, `VersionedTransaction` and `solana_entry` come from the crates above. Move your own
`solana-transaction` and `solana-message` to 6, and `solana-entry` or another crate you pin
to an exact Agave version to 4.5.2. The `geyser-rs` and `shreds-rs` starters pin
`solana-rpc-client`: with `=4.4.2` left in place, Cargo finds no version that fits. With two
majors in one build, the compiler reports two different types with the same name.

- **Block markers.** The parent and block ids inside a marker
  (`BlockComponentPayload::BlockMarker`) are `BlockId` instead of `Hash`. Call `.to_hash()`
  on one to get the `Hash`; `Hash` converts with `.into()`.
- **Making block components.** `BlockComponent::new_entry_batch` and
  `BlockComponent::new_block_marker` are now only for Agave's own tests. Write
  `BlockComponent::EntryBatch(entries)` and `BlockComponent::BlockMarker(marker)`.
  `new_entry_batch` refused an empty list; `EntryBatch` does not.
- **`EntryView`.** `solana_entry::entry::EntryView<D>` needs `D: AsRef<[u8]>` instead of
  `D: TransactionData`: use `Bytes` where you had `Arc<Vec<u8>>`.
- **Constants and errors of v1 messages.** `solana-message` 6 no longer has
  `v1::MAX_ADDRESSES`, `v1::MAX_INSTRUCTIONS` and `v1::MAX_SIGNATURES`, nor
  `MessageError::{InvalidHeapSize, TooManySignatures, DuplicateAddresses}`.

## A check that now accepts more

`sanitize()` on a v1 message, which `VersionedTransaction::verify_and_hash_message()` also
runs, used to reject more than 64 addresses, more than 64 instructions, more than 12
signatures, a repeated address, and a heap size that is out of range or not a multiple of
1024. `solana-message` 6 checks what
the wire format can hold (255 addresses, 255 instructions) and leaves the other limits to the
bank. If your code took a successful `sanitize()` to mean that a bank would accept the
transaction, check those limits yourself or simulate the transaction.
[Limits by Agave version](transaction-v1.md#signed-transaction-checks)

Decoding is not affected: `decode_entries` and the UDP receiver accept what they accepted.

## UDP

`solana_stream_sdk::shred` is unchanged. Its tests compare it with `solana-ledger` 4.5.2 now.
Leaders on Agave 4.5 no longer leave room for a retransmitter's signature in the last erasure
batches of a slot. The SDK reads both forms, as Agave does, because leaders on older versions
still send the earlier one.
