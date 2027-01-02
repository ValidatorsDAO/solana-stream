//! Plays the Shreds cases over QUIC to the client of the Rust SDK.

use std::{path::Path, time::Duration};

use solana_stream_sdk::shredstream::{
    quic_wire::{ShredsQuicDelivery, ShredsQuicError},
    ShredsFilter, ShredsQuicClient,
};
use stream_cases::{case::Case, play, CERTIFICATE};
use tokio::{net::TcpListener, runtime::Runtime, time::timeout};

/// The local server answers at once, so this much silence is an end of the stream.
const SILENCE: Duration = Duration::from_millis(500);

#[test]
fn every_transaction_arrives_over_quic() {
    // The client reads which certificates to trust from here. Nothing else runs yet.
    let trusted = Path::new(env!("CARGO_TARGET_TMPDIR")).join("shreds-quic.pem");
    std::fs::write(&trusted, CERTIFICATE.pem()).unwrap();
    std::env::set_var("SSL_CERT_FILE", &trusted);

    Runtime::new().unwrap().block_on(async {
        for name in [
            "shreds-end",
            "shreds-error",
            "shreds-limit",
            "shreds-silence",
        ] {
            let path = format!("{}/../cases/{name}.json", env!("CARGO_MANIFEST_DIR"));
            let case = Case::read(path);
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = format!("quic://{}", listener.local_addr().unwrap());
            tokio::spawn(play(case.clone(), listener));
            for stream in &case.streams {
                read(&case, stream, &endpoint).await;
            }
        }
    });
}

async fn read(case: &Case, stream: &stream_cases::case::Stream, endpoint: &str) {
    let addresses = (0..case.addresses.unwrap_or(1)).map(|i| format!("{i:044}"));
    let client = ShredsQuicClient::endpoint(endpoint).filter(ShredsFilter::for_accounts(addresses));
    let mut client = match client.connect().await {
        Ok(client) => client,
        Err(ShredsQuicError::Rejected { status, message }) => {
            let end = stream.end.as_ref().unwrap();
            assert_eq!(
                (i32::from(status), &message),
                (end.code() as i32, &end.message)
            );
            return;
        }
        Err(error) => panic!("{error}"),
    };
    let mut slots = Vec::new();
    while let Ok(next) = timeout(SILENCE, client.next()).await {
        let Some(transaction) = next.unwrap() else {
            break;
        };
        let slot = transaction.slot;
        let decoded = transaction.decode().unwrap();
        assert_eq!(decoded.signatures[0].as_ref()[..8], slot.to_le_bytes());
        let whole = transaction.delivery == ShredsQuicDelivery::Datagram;
        assert!(
            !whole || ![110, 113].contains(&slot),
            "too large for a datagram"
        );
        slots.push(slot);
    }
    // A large transaction has a stream of its own, and can come before or after the others.
    slots.sort_unstable();
    assert_eq!(slots, (stream.live..=stream.until).collect::<Vec<_>>());
}
