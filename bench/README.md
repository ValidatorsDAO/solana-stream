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

The benchmarks make shreds from these entries with Agave's `Shredder`, a fixed key and a fixed random seed, in three deliveries: ordered; reordered, where a shred arrives up to 63 places from its turn; and lossy, which is reordered with one shred in five missing.

## Stream cases

[`cases/`](cases/README.md) has streams that end, fall silent, refuse a position, repeat or reorder updates, and `server/` plays them to a client in any language.

## Run

| Command                                                   | What it reports                                                                                                                                                                                       |
| --------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `cargo bench -p solana-stream-bench --bench time`         | Time per block. It needs a machine that does nothing else.                                                                                                                                            |
| `cargo bench -p solana-stream-bench --bench instructions` | Instructions for the sample, counted by Valgrind (Linux). Other programs do not change the count, so use this one to compare two versions. It needs `cargo install gungraun-runner --version 0.20.2`. |

Both measure the same work:

- `decode_entries`: from the bytes of a Shreds message to its transactions.
- `shreds_to_transactions`: from the datagram, after the socket, to the transactions. It checks and keeps each shred, repairs what is missing and decodes the entries. It does not check the leader's signature, and does not include the network.
