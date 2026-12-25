//! The UDP socket.

use crate::Result;
use std::time::Instant;
use tokio::net::UdpSocket;

pub(super) const DEFAULT_MAX_DATAGRAM_SIZE: usize = 65_536;

/// A raw UDP datagram without any decoding assumptions.
#[derive(Debug, Clone)]
pub struct UdpDatagram {
    /// Raw payload bytes.
    pub payload: Vec<u8>,
    /// Timestamp when the packet was received locally.
    pub received_at: Instant,
    /// Source address of the packet.
    pub from: std::net::SocketAddr,
}

/// Minimal UDP receiver for Shredstream traffic.
pub struct UdpShredReceiver {
    pub(super) socket: UdpSocket,
    pub(super) buffer: Vec<u8>,
}

impl UdpShredReceiver {
    /// Bind to a local address and prepare a UDP receiver.
    ///
    /// `bind_addr` is the local `ip:port` where shreds will be sent.
    /// `max_datagram_size` allows overriding the receive buffer size; defaults to 64 KiB.
    pub async fn bind(
        bind_addr: impl AsRef<str>,
        max_datagram_size: Option<usize>,
    ) -> Result<Self> {
        let socket = UdpSocket::bind(bind_addr.as_ref()).await?;
        let size = max_datagram_size
            .unwrap_or(DEFAULT_MAX_DATAGRAM_SIZE)
            .max(2048);

        Ok(Self {
            socket,
            buffer: vec![0u8; size],
        })
    }

    /// Return the bound local address.
    pub fn local_addr(&self) -> Result<std::net::SocketAddr> {
        Ok(self.socket.local_addr()?)
    }

    /// Receive a single UDP datagram without decoding.
    pub async fn recv_raw(&mut self) -> Result<UdpDatagram> {
        let (len, from) = self.socket.recv_from(&mut self.buffer).await?;
        let received_at = Instant::now();
        let payload = self.buffer[..len].to_vec();

        Ok(UdpDatagram {
            payload,
            received_at,
            from,
        })
    }
}
