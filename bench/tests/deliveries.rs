use solana_stream_bench::SAMPLE;

#[path = "../benches/shreds/mod.rs"]
mod shreds;
use shreds::{datagrams, receive, Delivery};

#[tokio::test]
async fn every_delivery_yields_every_transaction() {
    let sent = datagrams(SAMPLE, Delivery::Ordered).len();
    for delivery in Delivery::ALL {
        let arrived = datagrams(SAMPLE, delivery);
        assert_eq!(arrived.len() < sent, matches!(delivery, Delivery::Lossy));
        assert_eq!(receive(&arrived).await, 64, "{delivery:?}");
    }
}
