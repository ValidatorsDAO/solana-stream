# Performance measurements

These results describe **separate local benchmarks**, not a single end-to-end speedup or a guarantee of public-network latency. The measurements originally appeared alongside the [SDK v4 announcement](https://erpc.global/en/news/2026/11/07/erpc-solana-stream-sdk-v4-20261107/).

| Area measured | Reported result | What it does (and does not) mean |
| --- | --- | --- |
| Rust UDP internal datagram processing | Approximately **108×** faster than the preceding local implementation | Internal processing throughput; **not** an end-to-end or network-latency comparison |
| TypeScript event queue | Approximately **4×** greater local throughput | Queue-processing performance; **not** four times faster Solana transaction delivery |
| Reconnection after a local gRPC disconnect | Median receive resumption **552 ms → 103 ms** | Specific local tonic test; **not** a cross-region recovery-time guarantee |

**Methodology and test artifacts:** [PR #129](https://github.com/ValidatorsDAO/solana-stream/pull/129). These measurements are independent and must not be multiplied or combined.

## Agave 4.5 audit

### UDP observations and erasure recovery

Two release binaries replayed the same signed Agave slot with two FEC sets. Each ordered replay yielded one transaction. With four data shards missing per set, surviving data reversed and a duplicate included, the baseline delivered 0/128 transactions and the candidate delivered 128/128. Both delivered 128/128 on ordered input and 896/896 in the loopback test.

| Captured replay, first matched process pair | Rust 5.0 baseline | Candidate |
| --- | ---: | ---: |
| Ordered internal packet handling p50/p95/p99/p99.9 (µs) | 0.458 / 7.000 / 4,030 / 20,097 | 0.417 / 4.833 / 4,340 / 25,123 |
| Loss/reordering internal p50/p95/p99/p99.9 (µs) | 0.792 / 19.167 / 8,028 / 39,946 | 0.791 / 454.833 / 20,117 / 101,055 |
| Loopback first send to first decoded transaction p50/p95/p99/p99.9 (ms) | 67.7 / 487.8 / 992.9 / 1,904.8 | 26.0 / 219.2 / 325.4 / 738.5 |
| Allocations per ordered / loss datagram | 1.84 / 3.26 | 1.86 / 5.11 |

Concurrent native builds affected timing on this Apple M2 Max. Across two runs per binary, ordered throughput ranges overlapped (1,622–7,239 vs 3,082–6,729 datagrams/s). Loss now incurs reconstruction work. The baseline did less work and delivered no transaction on that input. A separate reverse-order slot-assembly measurement recorded 757 → 118 allocations per slot. Recovery from exactly 32 independent shards avoided a second parity pass. With 16 data shards missing this reduced CPU time from 1,474 to 1,076 µs per FEC relative to the initial implementation in the PR. [Full results, fixtures and reproduction commands](https://github.com/ValidatorsDAO/solana-stream/pull/150)

The optional UDP block-time monitor now samples the first accepted data shred for a slot. In a 65,536-observation test interleaving eight slots, SDK-owned timestamp records fell from 65,536 to eight and placeholder string capacity from 983,040 bytes to zero. At most 128 SDK samples wait for an RPC result; the monitor expires old samples, rotates retries and allows two concurrent RPC requests per shared cache. Its moving average now describes sampled slots. This diagnostic uses RPC block time and the local wall clock. The loopback timings above use a monotonic clock. [Latency monitor change](https://github.com/ValidatorsDAO/solana-stream/pull/153)

### What a recovery costs the following transaction

The two UDP modes were compared in the **same release binary** on an Ubuntu 24.04 x64 runner. A loopback sender queued a pair of datagrams before a single receiver was allowed to read either. The first datagram either triggered repair of a damaged block-header FEC set or was a duplicate that triggered no repair. The second completed a healthy, signed transaction from a different slot. Time starts just before sending that second datagram and ends when its transaction has been decoded. The four combinations were interleaved, with 64 warmups and 2,048 measured bursts per combination.

| Preceding datagram | Receiver mode | p50 | p95 | p99 | p99.9 |
| --- | --- | ---: | ---: | ---: | ---: |
| Reaches repair threshold | `data-only` | 9.9 µs | 11.4 µs | 17.4 µs | 31.4 µs |
| Reaches repair threshold | `recover` | 359.9 µs | 382.3 µs | 495.3 µs | 738.8 µs |
| Duplicate, no repair | `data-only` | 10.3 µs | 11.9 µs | 17.8 µs | 25.7 µs |
| Duplicate, no repair | `recover` | 10.3 µs | 11.9 µs | 17.9 µs | 27.6 µs |

Both modes delivered the **following healthy transaction** in 2,048/2,048 bursts per case. Only `recover` also delivered the repaired block header. A separate signed-transaction test withheld four data shreds per FEC set and supplied enough parity. Only `recover` delivered the affected transaction. When the original packets arrived late, recovery delivered the transaction before the originals completed the set, and `data-only` delivered it when they completed it.

This experiment isolates queueing behind one recovery on loopback. A first-observation win rate requires comparing signature timestamps across competing feeds. Run the same comparison on your deployment hardware with `cargo test --release --locked -p solana-stream-sdk --features udp --test udp_recovery_modes -- --ignored --nocapture`. [Runner output](https://github.com/ValidatorsDAO/solana-stream/actions/runs/46882740082/job/143465789446) · [Choosing a receiver mode](udp-shreds.md#choose-a-recovery-mode)

### The repair itself

Any 32 shards of a set give the other 32: at each byte, the 64 are the values of one polynomial. Each missing shard is a sum of the 32 that arrived, multiplied by factors. Until 6.0.0 the codec multiplied one byte at a time. 6.1.0 uses the SIMD instructions of the processor, AVX2 where it has them and NEON on ARM64. From 6.2.0 the factors come from Lagrange's formula, where a matrix was inverted before, and four sums are made at once.

| Instructions for 64 mainnet transactions, SHA-256 left out | 6.0.0 | 6.1.0 | 6.2.0 | The same without AVX2 |
| --- | ---: | ---: | ---: | ---: |
| Shreds in order | 991,560 | 994,842 | 994,357 | 990,085 |
| Reordered | 19,061,013 | 4,960,690 | 2,275,350 | 13,117,562 |
| Reordered, one in five missing | 19,044,513 | 4,928,416 | 2,170,246 | 13,027,758 |

Counted by Valgrind 3.26 on x86-64 with Rust 1.99.1. For the last column, the question for AVX2 in `shred/codec/sum.rs` was answered with no. SHA-256 is left out because Valgrind has no SHA instructions, and its 13,132,404 are the same in every column. These are instructions, not time, and NEON was not counted. [Input, deliveries and how to run it](../bench/README.md)

In time, for the 409 transactions of mainnet slot 485402241, with AVX2 and the SHA instructions of the processor:

| Median of 5 rounds | 6.0.0 | 6.1.0 | 6.2.0 |
| --- | ---: | ---: | ---: |
| Shreds in order | 0.59 ms | 0.65 ms | 0.60 ms |
| Reordered | 7.90 ms | 2.95 ms | 2.06 ms |
| Reordered, one in five missing | 7.27 ms | 2.84 ms | 1.99 ms |

The three ran in turn on an AMD Ryzen 9 5950X that did other work too (load 16 to 35 on 32 threads), with Rust 1.99.1. In each round 6.2.0 was 1.38 to 1.58 times as fast as 6.1.0 for the two reordered cases. Shreds in order need no repair, and the differences there are noise.

### Transaction watcher

The built-in Pump.fun mint finder used Base58 formatting to test whether a candidate mint was the System Program address. Comparing the binary public keys removes that conversion. The same code path now recognizes the canonical Token-2022 program ID. Custom mint finders retain their callback behavior.

The release-mode harness measures already-decoded, synthetic transactions in batches of 100. On an Apple M2 Max with Rust 1.99.1, each process warmed up 1,000 batches per hit rate and measured 20,000. The table gives medians across three runs per binary, interleaved on the same host.

| Program hits | Throughput before → after (M transactions/s) | Median before → after per 100 transactions |
| --- | --- | --- |
| 0% | 1.52 → 1.86 | 10.04 → 10.04 µs |
| 10% | 1.59 → 1.90 | 15.21 → 13.25 µs |
| 100% | 0.43 → 0.49 | 60.83 → 39.42 µs |

For 100% hits, batch p95/p99/p99.9 went from 461/3547/21676 µs to 350/3370/18871 µs. Process CPU time for all three hit rates went from 1.86 to 1.40 seconds. Host scheduling affected the tails and the miss-only throughput. The changed comparison executes only on the hit path. Reproduce with `cargo run -p solana-stream-sdk --release --example program_watch_bench`. [Watcher change and measurement conditions](https://github.com/ValidatorsDAO/solana-stream/pull/149)

### Shreds native callback

The native Shreds gRPC client serializes a borrowed byte slice directly into the published JSON callback format. For a deterministic 8 KiB payload, the original serializer made 17 allocator calls and requested 328,315 bytes. The borrowed serializer made 9 calls and requested 65,408 bytes. At 64 KiB the counts were 20 → 12 calls and 2,622,075 → 524,160 bytes. These measurements count Rust allocator requests including reallocations during serialization. They exclude the JS runtime and queued callback strings.

The loopback harness of that change timestamped a server write and its corresponding JavaScript callback, checked the entire JSON result including ordering, and reported throughput, percentiles, CPU time and process peak RSS. The sender limits outstanding messages to the chosen burst size. Today `bench/stream.cjs` measures up to the bytes in a `Uint8Array`, so for `subscribeEntries` it includes `JSON.parse` and reports about half of the messages/s below for the same binary. Its numbers do not compare with the ones in the next paragraph. Applications that parse JSON, perform asynchronous work or receive from a remote provider have additional costs. The native addon uses a nonblocking threadsafe callback queue. Its memory use can grow when the event loop cannot keep up. [Native harness and comparison](https://github.com/ValidatorsDAO/solana-stream/pull/148)

On a single Linux x64 Actions runner, each binary delivered all 8,192 messages in each of three interleaved release runs. Every message carried 8 KiB and the sender allowed 32 outstanding. Each process warmed up on 256 messages. The base delivered 6,965 messages/s and the candidate 23,975. Median run p50/p95/p99/p99.9 went from 2.383/4.370/4.659/4.815 ms to 0.688/1.377/1.513/1.576 ms. Process CPU time fell from 1,356 ms to 523 ms. Peak RSS rose from 75,004 to 76,032 KiB. [Same-runner comparison](https://github.com/ValidatorsDAO/solana-stream/actions/runs/46836938913/job/143307754805)

A candidate ARM64 addon built on macOS 26 also loaded on macOS 27.2 with Node 24.22.3. On the public Shreds example endpoint it delivered 64 messages in 2.388 seconds. The published entry decoder read 1,816 transactions with zero decode errors. The service did not expose a validator version in this subscription.

`subscribeEntriesBinary` (2.2.0) hands over the bytes and skips the JSON on both sides. Today's harness, with 2,048 messages of 30,614 bytes (what 32 mainnet transactions take), 8 outstanding, and an application that ends up with a `Uint8Array` either way:

| Median of three runs, interleaved | `subscribeEntries` and `JSON.parse` | `subscribeEntriesBinary` |
| --- | ---: | ---: |
| CPU time of the process, server included | 2,808 ms | 247 ms |
| From the write of the server to the bytes in the application, p50 | 8.8 ms | 0.56 ms |
| Peak RSS | 85,960 KiB | 132,204 KiB |

AMD Ryzen 9 5950X, Node.js 24.24.0. The machine did other work at the same time (load about 110 on 32 threads), so read the ratio of the CPU times, and not the times. The p50 depends on that load. The buffers wait for the garbage collector: the peak was 148,824 KiB after 60,000 messages. Reproduce with `node bench/stream.cjs <addon> 30614 2048 8 binary`, and without `binary`.

### Geyser updates to your handler

`GeyserClient` of the TypeScript SDK 4.4.0 takes every update that has arrived at once. The official client, `@triton-one/yellowstone-grpc` 10.1.0, asks its native part for each update on its own. Both run the same Rust client underneath, and both had the same receive windows here. The handler reads the slot and the index of each transaction and checks that none is missing.

| Median of the rounds | Official client | `GeyserClient` 4.4.0 | Rounds |
| --- | ---: | ---: | ---: |
| Updates a second, as fast as the client takes them | 9,449 | 39,087 | 5 |
| CPU time of the process for each of them | 90.3 µs | 30.4 µs | 5 |
| The same with `subscribeWithReconnect`, updates a second | 9,275 | 32,274 | 5 |
| The same with `for await`, updates a second | 12,473 | 69,754 | 5 |
| Of 20,000 updates a second, taken | 10,813 | 20,014 | 5 |
| At 3,000 updates a second: from the server to the handler, mean | 0.64 ms | 0.47 ms | 10 |
| At 1,000 updates a second, mean | 0.55 ms | 0.45 ms | 10 |
| At 300 updates a second, mean | 1.25 ms | 1.29 ms | 5 |

The two clients ran in turn, each in a process of its own, against a server on the same machine that sends transactions of a mainnet block: AMD Ryzen 9 5950X, Node.js 24.24.0. The machine did other work at the same time (load 21 to 77 on 32 threads), so read the ratios and not the times: a quiet machine takes more updates with either client. As fast as it could, `GeyserClient` took 3.1 to 4.1 times as many updates in each round, for 2.9 to 3.6 times less CPU time, and with `for await` 2.9 to 7.6 times as many. The official client kept up with 20,000 updates a second in two of the five rounds. At 3,000 a second and below, the delays are about the same: only the three updates of a slot arrive together. An update from a remote server has the network on top.

`GeyserClient` hands over one update after the other, each in a turn of the event loop, like the official client. What a handler awaits without I/O or a timer is done before the next update, and timers and I/O run in between. That costs a part of what the batches save.

Run it with `node bench/geyser.mjs [updates a second] [rounds]`. The file says what to build first. The [Geyser client comparison](https://github.com/ValidatorsDAO/solana-stream/actions/workflows/geyser-bench.yml) workflow does the same on a GitHub runner.

### Python and Go

What the Python SDK 0.1.0 takes from a server on the same machine, next to `grpcio` alone, which has no reconnect, no position and no notice of lost updates:

| Median of 5 rounds (lowest to highest) | `grpcio` | `grpcio`, same messages | Python SDK |
| --- | ---: | ---: | ---: |
| Transactions a second, as fast as the client takes them | 23,622 (22,925–24,086) | 12,793 (12,086–13,723) | 12,945 (12,100–13,487) |
| CPU time of the process for each of them | 43.5 µs | 79.7 µs | 85.1 µs |
| At 3,000 a second: from the server to the handler, mean | 0.19 ms (0.18–0.19) | 0.19 ms (0.19–0.21) | 0.23 ms (0.22–0.23) |
| At 300 a second, mean | 0.29 ms (0.27–0.30) | 0.27 ms (0.27–0.29) | 0.32 ms (0.31–0.33) |

The SDK asks for slots and block metas too, because they tell it where to go on after a cut. The test server has only three transactions in a slot, so these double the messages here, and the middle column receives them as well. A mainnet slot has hundreds of transactions, and there they hardly count. With the same messages, the SDK took 5 to 14% more CPU time than `grpcio` alone.

The Go SDK took 125,240 to 132,409 transactions a second in five rounds, with the same extra messages. That is with the reconnect layer. There is no Go client without it to compare with.

All of them ran in turn on [one GitHub runner](https://github.com/ValidatorsDAO/solana-stream/actions/runs/52996969478): four cores of an AMD EPYC 9V74, Python 3.14.10 with `grpcio` 1.86.1 and `protobuf` 7.37.1, Go 1.26. The transactions are from a mainnet block but have no status and no logs, so real ones are larger and take longer. The handler reads the slot and the index, checks that none is missing, and does nothing else. A Python stream does all its work on one processor core, your handler included. An update from a remote server has the network on top.

Run it with `python bench/geyser.py [updates a second] [rounds]`, and in `package/go` with `go test -run '^$' -bench Updates -benchtime 3s -count 5`. The [Geyser client comparison](https://github.com/ValidatorsDAO/solana-stream/actions/workflows/geyser-bench.yml) workflow does both.

### Geyser handler queue

The TypeScript Geyser starter used a bounded waiting queue but started asynchronous handlers without waiting for them. A slow handler could accumulate a promise for every accepted update, and a replay could reach user code while an earlier bank invalidation was pending. The starter now processes returned promises in arrival order, keeps the synchronous drain path, and stops if the control-event reserve is exhausted.

With a blocked handler, 4,096 updates delivered in bursts of 64, and a waiting capacity of 128, the old runner started 4,096 handlers concurrently. The new runner ran one, queued 128, and dropped the other 3,967 according to the existing data-overflow policy. All accepted updates completed when the handler resumed. In a separate synchronous one-million-update run with metrics off, no data was dropped. Median throughput over seven alternating rounds on Node 24.22.3 went from 130,240 to 241,509 updates/s. [Handler benchmark, configuration and limitations](https://github.com/ValidatorsDAO/solana-stream/pull/151)

## gRPC flow control

A small HTTP/2 receive window may throttle an otherwise fast streaming consumer. SDK 5.0.0 configures **16 MiB stream and connection receive windows** with adaptive sizing disabled for Rust `ShredstreamClient::connect`. Rust consumers using the upstream re-exported `GeyserGrpcClient` need to apply `tune_geyser_grpc_builder` themselves.

The TypeScript `GeyserClient` applies these defaults from npm **4.1.0** on; 4.0.0 and earlier use the upstream ones. Endpoint and channel options can be overridden by callers.

Receive-window tuning does not override server limits, prevent UDP packet loss, or fix an overloaded consumer. See the [ERPC flow-control explanation](https://erpc.global/en/faq/grpc/general/) for details.

## Audit decisions

| Path | Decision and operational consequence |
| --- | --- |
| UDP receive and validation | Keep structural parsing, Merkle verification for recovery and explicit leader verification boundaries. The public raw datagram owns its bytes. An ownership change here would affect receivers retaining a datagram and needs a separate end-to-end comparison. |
| Reed–Solomon | Use the fixed interoperable codec only when the input threshold is met. Direct observations can complete without waiting for parity. Recovery adds CPU work during loss and can delay subsequent datagrams on a single receive task. |
| Yellowstone transport | Retain separate 16 MiB connection and stream windows and existing caller overrides. A larger receive window or compression would need a same-provider comparison under the target RTT and stream mix. |
| Reconnect and replay | A replay may resend transactions. The TypeScript starter awaits asynchronous invalidations in stream order. Applications own idempotency, fork rollback and the handling of data dropped under sustained overload. |
| Entry decoding at the JS boundary | The native decoder borrows its input Buffer and returns the existing JSON shape, including decimal-string v1 priority fees. Synchronous decoding and JS object creation still cost event-loop time. A new binary or worker API needs its own ownership and cancellation contract. |
| Rust code generation | Keep portable release settings and existing library implementations. The one exception is the erasure code in the repair of shreds, which is the SDK's own. It asks the processor for AVX2 when it runs and needs `unsafe` for the SIMD loads and stores. No processor is required to have it. |

## Rust UDP dependencies in v5

The Rust SDK 5.0 `udp` feature replaces `solana-ledger` with its own Agave 4.4.1-compatible shred decoder. The release recorded a reduction from **648 to 419 resolved normal dependencies** in the relevant dependency-tree comparison. This is a build/dependency improvement, not evidence that an application will be 108× faster. Tests in the repository still use `solana-ledger` as a dev-dependency and can require additional build tooling.

See the [v5 release](https://github.com/ValidatorsDAO/solana-stream/releases/tag/v5.0.0), [migration guide](migration-v5.md), and [changelog](../CHANGELOG.md).

[Back to README](../README.md)
