//! How many instructions the work takes, counted by Valgrind on the sample. Other programs on
//! the machine do not change the count, so it can compare two versions anywhere.

use std::hint::black_box;

use gungraun::{library_benchmark, library_benchmark_group, main};
use solana_stream_bench::{decode, SAMPLE};
use solana_stream_sdk::UdpDatagram;
use tokio::runtime::{Builder, Runtime};

mod shreds;
use shreds::{datagrams, receive, Delivery};

fn setup(delivery: Delivery) -> (Runtime, Vec<UdpDatagram>) {
    let runtime = Builder::new_current_thread().build().unwrap();
    (runtime, datagrams(SAMPLE, delivery))
}

#[library_benchmark]
fn decode_entries() -> usize {
    decode(black_box(SAMPLE))
}

#[library_benchmark(setup = setup)]
#[bench::ordered(Delivery::Ordered)]
#[bench::reordered(Delivery::Reordered)]
#[bench::lossy(Delivery::Lossy)]
fn shreds_to_transactions((runtime, datagrams): (Runtime, Vec<UdpDatagram>)) -> usize {
    runtime.block_on(receive(black_box(&datagrams)))
}

library_benchmark_group!(
    name = all,
    benchmarks = [decode_entries, shreds_to_transactions]
);
main!(library_benchmark_groups = all);
