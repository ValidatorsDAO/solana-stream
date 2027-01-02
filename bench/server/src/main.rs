//! stream-cases <case.json> [address, default 127.0.0.1:0]
//!
//! Prints a JSON line with the address it listens on and the certificate that a client over QUIC
//! has to trust, and one for each subscription.

use serde_json::json;
use stream_cases::{case::Case, play, report, CERTIFICATE};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .ok_or("usage: stream-cases <case.json> [address]")?;
    let address = args.next().unwrap_or_else(|| "127.0.0.1:0".to_owned());
    let case = Case::read(path);
    let listener = TcpListener::bind(address).await?;
    report(&json!({
        "listening": listener.local_addr()?.to_string(),
        "certificate": CERTIFICATE.pem(),
    }));
    play(case, listener).await
}
