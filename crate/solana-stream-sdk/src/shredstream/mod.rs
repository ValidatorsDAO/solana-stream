//! Shredstream gRPC (`ShredstreamClient`), Shreds QUIC (`ShredsQuicClient`), and
//! unified server-side filter builders (`ShredsFilter`).

pub mod filter;
pub mod quic;
pub mod quic_endpoint;
mod quic_tls;
pub mod quic_wire;

pub use filter::{ShredsFilter, ShredsTxFilter};
pub use quic::{ShredsQuicBuilder, ShredsQuicSubscription};
pub use quic_endpoint::{parse_quic_endpoint, ShredsQuicClient, ShredsQuicEndpointBuilder};
pub use quic_wire::{
    decode_control_ack, decode_tx_frame, encode_control_request, encode_tx_frame,
    ShredsQuicDelivery, ShredsQuicError, ShredsQuicSubscribeAck, ShredsQuicTransaction,
    ShredsQuicTxFormat, ACK_MAGIC, CONTROL_MAGIC, FRAME_HEADER_BYTES, FRAME_WIRE_VERSION,
    MAX_CONTROL_PROTO_LEN, MAX_TX_PAYLOAD_BYTES, SHREDS_QUIC_ALPN, SHREDS_QUIC_DEFAULT_PORT,
};

use std::collections::HashMap;

use tonic::{
    codec::CompressionEncoding,
    transport::{Channel, Endpoint},
};

use crate::{
    shredstream_proto::{
        shredstream_proxy_client::ShredstreamProxyClient, CommitmentLevel, SubscribeEntriesRequest,
        SubscribeRequestFilterAccounts, SubscribeRequestFilterTransactions,
    },
    tune_grpc_endpoint, Result, SolanaStreamError,
};

/// Client wrapper for Shredstream gRPC (`SubscribeEntries`) with 16 MiB HTTP/2 flow-control
/// windows and transparent `zstd` / `gzip` response decompression enabled out of the box.
pub struct ShredstreamClient {
    client: ShredstreamProxyClient<Channel>,
}

impl ShredstreamClient {
    /// Connect to a Shredstream gRPC endpoint (for example `"http://shreds-ams6-1.erpc.global"`).
    pub async fn connect(endpoint: impl AsRef<str>) -> Result<Self> {
        let endpoint = Endpoint::from_shared(endpoint.as_ref().to_string())
            .map_err(SolanaStreamError::Transport)?;
        let channel = tune_grpc_endpoint(endpoint)
            .connect()
            .await
            .map_err(SolanaStreamError::Transport)?;
        let client = ShredstreamProxyClient::new(channel)
            .accept_compressed(CompressionEncoding::Zstd)
            .accept_compressed(CompressionEncoding::Gzip);
        Ok(Self { client })
    }

    /// Subscribe to entries using a raw [`SubscribeEntriesRequest`].
    pub async fn subscribe_entries(
        &mut self,
        request: SubscribeEntriesRequest,
    ) -> Result<tonic::Streaming<crate::shredstream_proto::Entry>> {
        let response = self
            .client
            .subscribe_entries(request)
            .await
            .map_err(SolanaStreamError::Status)?;
        Ok(response.into_inner())
    }

    /// Subscribe to entries using a [`ShredsFilter`] builder (or [`SubscribeEntriesRequest`]).
    ///
    /// # Example
    /// ```no_run
    /// use solana_stream_sdk::{ShredsFilter, ShredstreamClient};
    ///
    /// #[tokio::main]
    /// async fn main() -> Result<(), Box<dyn std::error::Error>> {
    ///     let mut client = ShredstreamClient::connect("http://shreds-ams6-1.erpc.global").await?;
    ///     let mut stream = client
    ///         .subscribe_with_filter(ShredsFilter::for_accounts([
    ///             "6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P",
    ///         ]))
    ///         .await?;
    ///     while let Some(entry) = stream.message().await? {
    ///         println!("slot={} bytes={}", entry.slot, entry.entries.len());
    ///     }
    ///     Ok(())
    /// }
    /// ```
    pub async fn subscribe_with_filter(
        &mut self,
        filter: impl Into<SubscribeEntriesRequest>,
    ) -> Result<tonic::Streaming<crate::shredstream_proto::Entry>> {
        self.subscribe_entries(filter.into()).await
    }

    /// Create an entries subscription request watching a single static account address.
    #[must_use]
    pub fn create_entries_request_for_account(
        account: impl AsRef<str>,
        commitment: Option<CommitmentLevel>,
    ) -> SubscribeEntriesRequest {
        Self::create_entries_request_for_accounts(
            vec![account.as_ref().to_owned()],
            Vec::new(),
            Vec::new(),
            commitment,
        )
    }

    /// Create an entries subscription request with multiple static accounts, owners, and filters.
    #[must_use]
    pub fn create_entries_request_for_accounts(
        accounts: Vec<String>,
        owners: Vec<String>,
        filters: Vec<crate::shredstream_proto::SubscribeRequestFilterAccountsFilter>,
        commitment: Option<CommitmentLevel>,
    ) -> SubscribeEntriesRequest {
        let mut account_filters = HashMap::new();
        account_filters.insert(
            "default".to_owned(),
            SubscribeRequestFilterAccounts {
                account: accounts,
                owner: owners,
                filters,
                nonempty_txn_signature: None,
            },
        );
        SubscribeEntriesRequest {
            accounts: account_filters,
            transactions: HashMap::new(),
            slots: HashMap::new(),
            commitment: Some(commitment.unwrap_or(CommitmentLevel::Processed) as i32),
        }
    }

    /// Create an empty entries subscription request (`CommitmentLevel::Processed`).
    #[must_use]
    pub fn create_empty_entries_request() -> SubscribeEntriesRequest {
        SubscribeEntriesRequest {
            accounts: HashMap::new(),
            transactions: HashMap::new(),
            slots: HashMap::new(),
            commitment: Some(CommitmentLevel::Processed as i32),
        }
    }

    /// Create a server-side filtered `SubscribeEntriesRequest` matching target program/account addresses.
    #[must_use]
    pub fn create_entries_request_for_transactions(
        filter_name: impl Into<String>,
        vote: Option<bool>,
        account_include: Vec<String>,
        account_exclude: Vec<String>,
        account_required: Vec<String>,
    ) -> SubscribeEntriesRequest {
        let mut transactions = HashMap::new();
        transactions.insert(
            filter_name.into(),
            SubscribeRequestFilterTransactions {
                vote,
                account_include,
                account_exclude,
                signature: None,
                account_required,
            },
        );
        SubscribeEntriesRequest {
            accounts: HashMap::new(),
            transactions,
            slots: HashMap::new(),
            commitment: Some(CommitmentLevel::Processed as i32),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prost::Message;

    #[test]
    fn shreds_filter_builder_roundtrips_to_grpc_request_and_quic_proto() {
        let filter = ShredsFilter::for_accounts(["6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P"])
            .account_exclude(["metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s"])
            .account_required(["TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA"]);

        let grpc_req = filter.to_entries_request();
        let bytes = filter.to_quic_proto_bytes().expect("explicit filter bytes");
        assert_eq!(bytes, grpc_req.encode_to_vec());

        let decoded = SubscribeEntriesRequest::decode(bytes.as_slice()).unwrap();
        let clause = decoded.transactions.get("target").unwrap();
        assert_eq!(clause.vote, None);
        assert_eq!(
            clause.account_include,
            vec!["6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P"]
        );
        assert_eq!(
            clause.account_exclude,
            vec!["metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s"]
        );
        assert_eq!(
            clause.account_required,
            vec!["TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA"]
        );
    }

    #[test]
    fn parse_quic_endpoint_accepts_host_port_and_quic_scheme() {
        assert_eq!(
            parse_quic_endpoint("shreds-ams6-1.erpc.global").unwrap(),
            ("shreds-ams6-1.erpc.global".to_owned(), 443)
        );
        assert_eq!(
            parse_quic_endpoint("shreds-ams6-1.erpc.global:8443").unwrap(),
            ("shreds-ams6-1.erpc.global".to_owned(), 8443)
        );
        assert_eq!(
            parse_quic_endpoint("quic://127.0.0.1:4433/").unwrap(),
            ("127.0.0.1".to_owned(), 4433)
        );
    }

    #[test]
    fn quic_wire_control_and_tx_frame_roundtrip() {
        let req = encode_control_request(Some("tok-1"), Some(&[0x08, 0x00])).unwrap();
        assert_eq!(&req[..4], b"SQ01");

        let mut ack_buf = Vec::new();
        ack_buf.extend_from_slice(b"SQA1");
        ack_buf.extend_from_slice(&[0, 1]);
        ack_buf.extend_from_slice(&1200u16.to_le_bytes());
        ack_buf.extend_from_slice(&0u16.to_le_bytes());
        let ack = decode_control_ack(&ack_buf).unwrap();
        assert!(ack.vote_excluded);
        assert_eq!(ack.max_datagram_payload, 1200);

        // Minimal Legacy 1-sig tx prefix: 1 signature (64B of 0xaa) + non-versioned header byte 0x01
        let mut raw_tx = vec![1u8];
        raw_tx.extend_from_slice(&[0xaa; 64]);
        raw_tx.extend_from_slice(&[1, 0, 0, 0]);
        let frame = encode_tx_frame(
            487_368_099,
            7,
            2,
            ShredsQuicTxFormat::Legacy,
            false,
            ShredsQuicDelivery::Datagram,
            &raw_tx,
        )
        .unwrap();
        let decoded = decode_tx_frame(&frame, ShredsQuicDelivery::Datagram).unwrap();
        assert_eq!(decoded.slot, 487_368_099);
        assert_eq!(decoded.entry_index, 7);
        assert_eq!(decoded.tx_index, 2);
        assert_eq!(decoded.format, ShredsQuicTxFormat::Legacy);
        assert!(!decoded.is_vote);
        assert_eq!(decoded.first_signature(), Some([0xaa; 64]));
        assert_eq!(
            decoded.signature_bs58().as_deref(),
            Some("4QuYxZ8wHiUWSRDBNgYuzbk6Bvj6nsHECYn7r4ZSc7mLsDz7v2QQV29y11SmWN5XzSBnAnw7mofZyg9ehu37kuXw")
        );
    }
}
