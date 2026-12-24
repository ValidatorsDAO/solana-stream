//! How long the work takes. Needs a machine that does nothing else.

use std::{hint::black_box, time::Duration};

use criterion::{criterion_group, criterion_main, BatchSize, Criterion, Throughput};
use solana_stream_bench::{
    decode, inputs,
    shreds::{datagrams, receive, Delivery},
};

fn benches(c: &mut Criterion) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    for input in inputs() {
        let transactions = decode(&input.entries);
        let mut group = c.benchmark_group(input.name);
        group.throughput(Throughput::Elements(transactions as u64));
        group.measurement_time(Duration::from_secs(3));
        group.bench_function("decode_entries", |b| {
            b.iter(|| decode(black_box(&input.entries)))
        });
        for delivery in Delivery::ALL {
            let mut seed = 0;
            let mut arrive = || {
                seed += 1;
                datagrams(&input.shreds, delivery, seed)
            };
            assert_eq!(runtime.block_on(receive(&arrive())), transactions);
            // A new order for each round. The codec remembers how it repaired the losses it
            // has seen, and a receiver does not see the same ones twice.
            group.bench_function(format!("shreds_to_transactions/{delivery:?}"), |b| {
                b.iter_batched_ref(
                    &mut arrive,
                    |datagrams| runtime.block_on(receive(black_box(datagrams))),
                    BatchSize::PerIteration,
                )
            });
        }
        group.finish();
    }
}

criterion_group!(all, benches);
criterion_main!(all);
