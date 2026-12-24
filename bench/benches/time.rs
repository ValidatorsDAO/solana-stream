//! How long the work takes. Needs a machine that does nothing else.

use std::{hint::black_box, time::Duration};

use criterion::{criterion_group, criterion_main, Criterion, Throughput};
use solana_stream_bench::{decode, inputs};

mod shreds;
use shreds::{datagrams, receive, Delivery};

fn benches(c: &mut Criterion) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    for (name, input) in inputs() {
        let transactions = decode(&input);
        let mut group = c.benchmark_group(name);
        group.throughput(Throughput::Elements(transactions as u64));
        group.measurement_time(Duration::from_secs(3));
        group.bench_function("decode_entries", |b| b.iter(|| decode(black_box(&input))));
        for delivery in Delivery::ALL {
            let datagrams = datagrams(&input, delivery);
            assert_eq!(runtime.block_on(receive(&datagrams)), transactions);
            group.bench_function(format!("shreds_to_transactions/{delivery:?}"), |b| {
                b.iter(|| runtime.block_on(receive(black_box(&datagrams))))
            });
        }
        group.finish();
    }
}

criterion_group!(all, benches);
criterion_main!(all);
