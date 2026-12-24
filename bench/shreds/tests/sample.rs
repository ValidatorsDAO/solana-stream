#[path = "../make.rs"]
mod make;

#[test]
fn the_shreds_of_the_sample_are_the_ones_agave_makes() {
    let sample = solana_stream_bench::sample();
    assert!(make::shreds(&sample.entries) == sample.shreds);
}
