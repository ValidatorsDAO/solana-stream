# Stream cases

Each file describes what a server does to a client, and what the application should end up with. A client in any language can play them: start the server with a file, connect, and compare.

```bash
cargo run -p stream-cases -- bench/cases/geyser-cut.json 127.0.0.1:10000
```

`starter.py` does that for a starter: it starts the program, reads the signatures it prints and compares. With `--shreds` it plays the Shreds cases, over gRPC and over QUIC.

```bash
python bench/cases/starter.py python client/geyser-py/main.py
python bench/cases/starter.py --shreds python client/shreds-py/main.py
```

The server prints a JSON line with its address, and one for each subscription: its number, the `from_slot` it asked for and how many addresses its filters have. It counts the subscriptions of all connections together, so start it again for each run. A Shreds case is there over gRPC and over QUIC, at the TCP and the UDP port of the address. For QUIC, trust the `certificate` in the first line.

| Field           | Meaning                                                                                                                                                                              |
| --------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `about`         | The case in words                                                                                                                                                                    |
| `service`       | `geyser`, or `shredstream` for Shreds over gRPC and QUIC                                                                                                                                                            |
| `addresses`     | How many addresses the client puts in its filters, in accounts and transactions together. The server refuses another number with `INVALID_ARGUMENT`. When absent, any number will do |
| `streams`       | What each subscription gets: the first one gets the first entry, and so on. After the last entry, each one gets the last entry again                                                 |
| `result.slots`  | Ranges of slots, both ends included, that the application must have whole: all three transactions of a slot in Geyser, the one transaction of a slot in Shreds. It counts each once      |
| `result.missed` | Whether the application must hear that updates may be missing                                                                                                                        |

The application may have more than `result.slots`. After a refused position, for example, one client goes on from the oldest slot there is and another from the live one, and both are right. It passes at the moment it has all of `result.slots` and, by then, has heard or not heard that updates may be missing, as `result.missed` says. It fails when a minute goes by without that.

A stream sends one round of updates for each slot, from the `from_slot` of the request or from `live`, up to `until`:

| Field             | Meaning                                                                                                                                                    |
| ----------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `live`            | The first slot for a request without a position. `GetSlot` gives the one of the next subscription                                                          |
| `until`           | The last slot                                                                                                                                              |
| `cut_short`       | Slot `until` has only its first transaction. A client that continues with the next slot misses the other two                                               |
| `end`             | How the stream ends: a gRPC `status`, `OK` for a clean end, and a `message`. When absent, the stream stays open and silent, and the connection stays alive |
| `oldest`          | A position before this slot is refused with `OUT_OF_RANGE`                                                                                                 |
| `refuse_position` | Every position is refused with `INTERNAL` and the text `from_slot is not supported`, as by a server without replay                                         |
| `times`           | Every update arrives this many times                                                                                                                       |
| `shuffled`        | Every group of four slots arrives backwards                                                                                                                |
| `per_second`      | How many slots a second it sends. When absent, as many as the client takes                                                                                  |

`INTERNAL` alone does not mean a refused position. A Geyser server ends the stream of a client that reads too slowly with the same status and the text `lagged to send an update`, and the position is good then (`geyser-lagged`).

For a slot, a Geyser stream has three transactions, an account, the block meta and the slot status, each for the filters that ask for it. The transactions are from the 64 in `bench/inputs/sample.entries`, without their status and logs. The first 8 bytes of a signature are replaced by the slot, little-endian, and the ninth by the index in the slot, so that each is there once. The bank of a slot has the number of the slot. A Shreds stream has one of the 64 transactions for each slot, with the slot in its signature in the same way. Over QUIC, the ones of the slots 110 and 113 are too large for a datagram and come in a stream of their own.

A stream without a slot, such as the second one of `shreds-limit`, is a refusal: the client gets the status of `end` instead of a stream. After that, QUIC has no status to send, so every other `end` closes the connection.

What the server does not do: it sends no pings, although a real one does right after the subscription and every 10 seconds, and a request that changes the filters later changes nothing.
