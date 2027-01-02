//! The Shreds QUIC service.

use std::{
    error::Error,
    net::SocketAddr,
    sync::{Arc, LazyLock},
    time::Duration,
};

use futures::StreamExt;
use prost::Message;
use quinn::{Connection, Endpoint, ServerConfig, TransportConfig};
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, CertifiedIssuer, DnType, IsCa, KeyPair,
    KeyUsagePurpose,
};
use solana_message::VersionedMessage;
use solana_stream_sdk::{
    shredstream::quic_wire::{
        encode_tx_frame, ShredsQuicDelivery, ShredsQuicTxFormat, ACK_MAGIC, CONTROL_MAGIC,
        MAX_CONTROL_PROTO_LEN, SHREDS_QUIC_ALPN,
    },
    shredstream_proto::SubscribeEntriesRequest,
};
use tonic::Status;

use crate::{shreds, Player};

const VOTE_PROGRAM: &str = "Vote111111111111111111111111111111111111111";

type Failure = Box<dyn Error + Send + Sync>;

/// Signs the certificates of this process, so a client has to trust it.
static ISSUER: LazyLock<CertifiedIssuer<'static, KeyPair>> = LazyLock::new(|| {
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    // With the name of the other certificate, OpenSSL takes that one for self-signed.
    params
        .distinguished_name
        .push(DnType::CommonName, "stream-cases");
    CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap()
});

/// The certificate that a client over QUIC has to trust.
pub static CERTIFICATE: LazyLock<&Certificate> = LazyLock::new(|| ISSUER.as_ref());

pub fn listen(address: SocketAddr) -> Result<Endpoint, Failure> {
    let key = KeyPair::generate()?;
    let mut params = CertificateParams::new(["localhost".to_owned(), address.ip().to_string()])?;
    params.use_authority_key_identifier_extension = true;
    let certificate = params.signed_by(&key, &*ISSUER)?;

    let provider = Arc::new(quinn::rustls::crypto::ring::default_provider());
    let mut tls = quinn::rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&quinn::rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(
            vec![certificate.der().clone()],
            key.serialize_der().try_into()?,
        )?;
    tls.alpn_protocols = vec![SHREDS_QUIC_ALPN.to_vec()];
    let tls = quinn::crypto::rustls::QuicServerConfig::try_from(tls)?;
    let mut config = ServerConfig::with_crypto(Arc::new(tls));
    let mut transport = TransportConfig::default();
    transport.keep_alive_interval(Some(Duration::from_secs(2)));
    config.transport_config(Arc::new(transport));
    Ok(Endpoint::server(config, address)?)
}

pub async fn serve(player: Player, endpoint: Endpoint) {
    while let Some(incoming) = endpoint.accept().await {
        let player = player.clone();
        tokio::spawn(async move {
            // A client that leaves in the middle is no error.
            if let Ok(connection) = incoming.await {
                let _ = subscription(&player, &connection).await;
            }
        });
    }
}

async fn subscription(player: &Player, connection: &Connection) -> Result<(), Failure> {
    let (mut answer, mut control) = connection.accept_bi().await?;
    let message = control.read_to_end(MAX_CONTROL_PROTO_LEN + 1_024).await?;
    let updates = filters(&message)
        .and_then(|request| player.next(None, shreds::addresses(&request), |slot, _| vec![slot]));
    answer.write_all(&reply(updates.as_ref().err())).await?;
    answer.finish()?;
    if let Ok(mut updates) = updates {
        while let Some(Ok(slot)) = updates.next().await {
            send(connection, slot).await?;
        }
        // What is still on its way would be lost with the connection.
        tokio::time::sleep(Duration::from_millis(100)).await;
        connection.close(0u32.into(), b"the case ends here");
    }
    connection.closed().await;
    Ok(())
}

/// The filters in the first message of a client: after 14 bytes and the token, if it has one.
fn filters(message: &[u8]) -> Result<SubscribeEntriesRequest, Status> {
    let invalid = || Status::invalid_argument("not a request for Shreds");
    let (header, rest) = message.split_first_chunk::<14>().ok_or_else(invalid)?;
    let token = usize::from(u16::from_le_bytes([header[8], header[9]]));
    let length = u32::from_le_bytes([header[10], header[11], header[12], header[13]]);
    let filters = rest.get(token..).ok_or_else(invalid)?;
    if header[..4] != CONTROL_MAGIC || filters.len() != length as usize {
        return Err(invalid());
    }
    SubscribeEntriesRequest::decode(filters).map_err(|_| invalid())
}

fn reply(refused: Option<&Status>) -> Vec<u8> {
    let (code, text) = refused.map_or((0, ""), |status| (status.code() as u8, status.message()));
    let mut reply = ACK_MAGIC.to_vec();
    reply.extend([code, 0, 0, 0]);
    reply.extend((text.len() as u16).to_le_bytes());
    reply.extend(text.as_bytes());
    reply
}

/// Sends the transaction of a slot in a datagram, or in a stream when it is too large for one.
async fn send(connection: &Connection, slot: u64) -> Result<(), Failure> {
    let transaction = shreds::of_slot(slot);
    let format = match transaction.message {
        VersionedMessage::Legacy(_) => ShredsQuicTxFormat::Legacy,
        VersionedMessage::V0(_) => ShredsQuicTxFormat::V0,
        VersionedMessage::V1(_) => ShredsQuicTxFormat::Simd0385V1,
    };
    let accounts = transaction.message.static_account_keys();
    let mut instructions = transaction.message.instructions().iter();
    let vote = instructions.any(|instruction| {
        accounts[usize::from(instruction.program_id_index)].to_string() == VOTE_PROGRAM
    });
    let raw = wincode::serialize(&transaction)?;
    let frame = |delivery| encode_tx_frame(slot, 0, 0, format, vote, delivery, &raw);
    let datagram = frame(ShredsQuicDelivery::Datagram)?;
    if connection.max_datagram_size() >= Some(datagram.len()) {
        connection.send_datagram_wait(datagram).await?;
    } else {
        let mut stream = connection.open_uni().await?;
        let frame = frame(ShredsQuicDelivery::UniStream)?;
        stream.write_all(&frame).await?;
        stream.finish()?;
    }
    Ok(())
}
