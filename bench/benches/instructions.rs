//! How many instructions the work takes, counted by Valgrind on the sample. Other programs on
//! the machine do not change the count. bench/README.md says where it can mislead.

use std::hint::black_box;

use gungraun::{library_benchmark, library_benchmark_group, main};
use solana_stream_bench::{
    decode, sample,
    shreds::{datagrams, receive, Delivery},
};
use solana_stream_sdk::UdpDatagram;
use tokio::runtime::{Builder, Runtime};

// The setups are not counted. They leak what they make, so that the count has no `drop` of it.
fn entries() -> &'static [u8] {
    sample().entries.leak()
}

fn setup(delivery: Delivery) -> (&'static Runtime, &'static [UdpDatagram]) {
    let runtime = Builder::new_current_thread().build().unwrap();
    let shreds = sample().shreds;
    // What a process does once, like making the tables of the codec, happens here. The other
    // order leaves the repairs of the counted one to do.
    runtime.block_on(receive(&datagrams(&shreds, delivery, 1)));
    let datagrams = datagrams(&shreds, delivery, 2);
    (Box::leak(Box::new(runtime)), datagrams.leak())
}

#[library_benchmark]
#[bench::sample(entries())]
fn decode_entries(input: &[u8]) -> usize {
    decode(black_box(input))
}

#[library_benchmark(setup = setup)]
#[bench::ordered(Delivery::Ordered)]
#[bench::reordered(Delivery::Reordered)]
#[bench::lossy(Delivery::Lossy)]
fn shreds_to_transactions((runtime, datagrams): (&Runtime, &[UdpDatagram])) -> usize {
    runtime.block_on(receive(black_box(datagrams)))
}

library_benchmark_group!(
    name = all,
    benchmarks = [decode_entries, shreds_to_transactions]
);
main!(library_benchmark_groups = all);
