# Stream cases

Each file describes what a server does to a client, and what the application should end up with. A client in any language can play them: start the server with a file, connect, and compare.

```bash
cargo run -p stream-cases -- bench/cases/geyser-cut.json 127.0.0.1:10000
```

The server prints a JSON line with its address, and one for each subscription: its number, the `from_slot` it asked for and how many addresses its filters have.

| Field           | Meaning                                                                                                               |
| --------------- | --------------------------------------------------------------------------------------------------------------------- |
| `about`         | The case in words                                                                                                     |
| `service`       | `geyser` or `shredstream`                                                                                             |
| `addresses`     | How many addresses the client puts in its filter. 1 when absent                                                       |
| `streams`       | What each subscription gets: the first one gets the first entry, and so on. One more fails with `FAILED_PRECONDITION` |
| `result.slots`  | Ranges of slots, both ends included, that the application must have. It counts a slot once                            |
| `result.missed` | Whether the application must hear that updates may be missing                                                         |

A stream sends one round of updates for each slot, from the `from_slot` of the request or from `live`, up to `until`:

| Field             | Meaning                                                                                                              |
| ----------------- | -------------------------------------------------------------------------------------------------------------------- |
| `live`            | The first slot for a request without a position. `GetSlot` gives it too                                              |
| `until`           | The last slot                                                                                                        |
| `then`            | `"silence"` keeps the stream open. `{ "status": "UNAVAILABLE" }` ends it with that gRPC status, `OK` for a clean end |
| `oldest`          | A position before this slot is refused with `OUT_OF_RANGE`                                                           |
| `refuse_position` | Every position is refused with `INTERNAL`, as by a server without replay                                             |
| `times`           | Every update arrives this many times                                                                                 |
| `shuffled`        | Every group of four slots arrives backwards                                                                          |

For a slot, a Geyser stream has a transaction, an account, the block meta and the slot status, each for the filters that ask for it. The transaction is one of the 64 in `bench/inputs/sample.entries`, without its status and logs. The first 8 bytes of its signature are replaced by the slot, little-endian, so that every slot has its own. A Shreds stream has one message with an empty list of entries.
