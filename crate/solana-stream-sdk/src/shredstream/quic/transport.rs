//! Quinn transport configuration and exact-sized unidirectional stream reader.

use std::{sync::Arc, time::Duration};

use bytes::{Bytes, BytesMut};
use tokio::{
    sync::{mpsc, Semaphore},
    task::JoinSet,
};

use super::super::{
    quic_tls::{default_root_store, SelfSignedEd25519Verifier},
    quic_wire::{parse_frame_tx_len, ShredsQuicError, FRAME_HEADER_BYTES, SHREDS_QUIC_ALPN},
};

const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(2);
const MAX_IDLE_TIMEOUT: Duration = Duration::from_secs(15);
const DATAGRAM_BUFFER_BYTES: usize = 16 << 20;
const INITIAL_MTU: u16 = 1_452;
const MAX_INFLIGHT_UNI_STREAMS: usize = 64;

pub(super) fn build_quinn_client_config(
    self_signed_pin: Option<[u8; 32]>,
    allow_unpinned_self_signed: bool,
) -> Result<quinn::ClientConfig, ShredsQuicError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| ShredsQuicError::InvalidConfig(e.to_string()))?;

    let mut crypto = if self_signed_pin.is_some() || allow_unpinned_self_signed {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(SelfSignedEd25519Verifier {
                provider,
                pinned: self_signed_pin,
            }))
            .with_no_client_auth()
    } else {
        builder
            .with_root_certificates(default_root_store())
            .with_no_client_auth()
    };
    crypto.alpn_protocols = vec![SHREDS_QUIC_ALPN.to_vec()];

    let quic_crypto = quinn::crypto::rustls::QuicClientConfig::try_from(crypto)
        .map_err(|e| ShredsQuicError::InvalidConfig(e.to_string()))?;

    let mut transport = quinn::TransportConfig::default();
    transport.keep_alive_interval(Some(KEEP_ALIVE_INTERVAL));
    transport.max_idle_timeout(Some(
        quinn::IdleTimeout::try_from(MAX_IDLE_TIMEOUT)
            .map_err(|e| ShredsQuicError::InvalidConfig(e.to_string()))?,
    ));
    transport.datagram_receive_buffer_size(Some(DATAGRAM_BUFFER_BYTES));
    transport.datagram_send_buffer_size(DATAGRAM_BUFFER_BYTES);
    transport.max_concurrent_uni_streams(1_024_u32.into());
    transport.initial_mtu(INITIAL_MTU);

    let mut cfg = quinn::ClientConfig::new(Arc::new(quic_crypto));
    cfg.transport_config(Arc::new(transport));
    Ok(cfg)
}

async fn read_uni_frame(recv: &mut quinn::RecvStream) -> Option<Bytes> {
    let mut header = [0u8; FRAME_HEADER_BYTES];
    recv.read_exact(&mut header).await.ok()?;
    let tx_len = parse_frame_tx_len(&header).ok()?;

    let mut buf = BytesMut::zeroed(FRAME_HEADER_BYTES + tx_len);
    buf[..FRAME_HEADER_BYTES].copy_from_slice(&header);
    recv.read_exact(&mut buf[FRAME_HEADER_BYTES..]).await.ok()?;

    // Reject trailing bytes so malformed frames never pass as valid transactions.
    let mut trailing = [0u8; 1];
    if !matches!(recv.read(&mut trailing).await.ok()?, None | Some(0)) {
        return None;
    }

    Some(buf.freeze())
}

pub(super) fn spawn_uni_pump(
    uni_conn: quinn::Connection,
    uni_tx: mpsc::Sender<Bytes>,
) -> tokio::task::JoinHandle<()> {
    let uni_sem = Arc::new(Semaphore::new(MAX_INFLIGHT_UNI_STREAMS));
    tokio::spawn(async move {
        let mut readers = JoinSet::new();
        loop {
            tokio::select! {
                accepted = uni_conn.accept_uni() => match accepted {
                    Ok(mut recv) => {
                        let Ok(sem_permit) = Arc::clone(&uni_sem).acquire_owned().await else {
                            break;
                        };
                        let Ok(chan_permit) = uni_tx.clone().reserve_owned().await else {
                            break;
                        };
                        readers.spawn(async move {
                            let _sem = sem_permit;
                            if let Some(frame) = read_uni_frame(&mut recv).await {
                                chan_permit.send(frame);
                            }
                        });
                    }
                    Err(_) => break,
                },
                Some(_) = readers.join_next(), if !readers.is_empty() => {}
            }
        }
        while readers.join_next().await.is_some() {}
    })
}
