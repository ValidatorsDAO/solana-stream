# Benchmarks

One input and one way to run them, so that a number can be repeated and two versions can be compared. This folder is not published.

## Inputs

`inputs/blocks.json` names mainnet blocks. This fetches them from a public RPC endpoint into `inputs/data/` and compares the SHA-256 of each file (Node.js 22 or later, no packages):

```bash
node bench/inputs/blocks.mjs
```

| Slot      | Transactions | Legacy / v0 / v1 |   Bytes |
| --------- | -----------: | ---------------: | ------: |
| 485402241 |          409 |   69 / 140 / 200 | 364,106 |
| 485402246 |          395 |   58 / 150 / 187 | 391,715 |
| 485402251 |          406 |   97 / 151 / 158 | 429,316 |

`inputs/sample.entries` holds the first 64 transactions of slot 485402241. It is in git, so the tests need no network.

A file is a row of messages. Each has its length in front (`u32`, little-endian) and is what one message of a Shreds gRPC stream carries: a serialized `Vec<Entry>`. The transactions are the real ones, in the order of the block. The RPC answer does not say where the entries of the block began, so each message has one entry with up to 32 transactions, `num_hashes` 1 and a zero hash.

Shreds are made from these entries with Agave's `Shredder` and a fixed key, into a `.shreds` file next to each `.entries` file, in the same form. `sample.shreds` is in git. For the blocks (this builds `solana-ledger`, which needs libclang and takes minutes):

```bash
cargo run -p solana-stream-bench-shreds --example make
```

The benchmarks deliver them in three ways: ordered; reordered, where a shred arrives up to 63 places from its turn; and lossy, which is reordered with one shred in five missing. The order and the losses come from a seed. Each round takes the next seed, because a receiver does not see the same losses twice.

Reordered shreds are repaired too: when the last data shred of a set arrives, enough others are there to have made it already.

## Stream cases

[`cases/`](cases/README.md) has streams that end, fall silent, refuse a position, repeat or reorder updates, and `server/` plays them to a client in any language.

## Run

| Command                                                   | What it reports                                                                                                                                                                                                |
| --------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `cargo bench -p solana-stream-bench --bench time`         | Time per block. It needs a machine that does nothing else.                                                                                                                                                     |
| `cargo bench -p solana-stream-bench --bench instructions` | Instructions for the sample, counted by Valgrind (Linux). Other programs do not change the count, so it can compare two versions on a busy machine. It needs `cargo install gungraun-runner --version 0.20.2`. |
| `python bench/geyser.py [updates a second] [rounds]`      | The same for the Python SDK and `grpcio` alone. For Go: `go test -run '^$' -bench Updates` in `package/go`. |
| `node bench/geyser.mjs [updates a second] [rounds]`       | From a loopback Geyser server to the handler: `GeyserClient` and the official client, with CPU time for each update and the delay. The file says what to build first.                                          |

Without the blocks of `inputs/data/`, `time` takes the sample. The two of Rust measure the same work:

- `decode_entries`: from the bytes of a Shreds message to its transactions.
- `shreds_to_transactions`: from the datagram, after the socket, to the transactions. It checks and keeps each shred, repairs what is missing and decodes the entries. It does not check the leader's signature, and does not include the network.

Two things to know when you read the numbers:

- `solana-ledger` must stay out of the package that measures, and out of the command that runs it (use `-p`, not `--workspace`). It turns on features of shared crates for the whole build, which a user of the SDK does not get. CI looks for it.
- Valgrind has no SHA instructions, so SHA-256 takes a slow path there. It is a large part of the count for reordered and lossy shreds, and a small one on a processor that has them. To compare two versions on those, take the count per function and leave `sha2` out: `callgrind_annotate target/gungraun/solana-stream-bench/instructions/all/shreds_to_transactions.lossy/*.out`.
