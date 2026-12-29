//! # Solana Stream SDK
//!
//! A Rust SDK for streaming Solana data using Shreds and gRPC.
//! This crate provides convenient wrappers around the Shreds protobuf definitions
//! for easier integration with Solana streaming services.

pub mod block_marker;
pub mod entries;
pub mod error;
pub mod redact;
#[cfg(feature = "udp")]
pub mod shred;
#[cfg(feature = "udp")]
pub mod shreds_udp;
pub mod shredstream;
pub mod transport;
pub mod txn;
pub use yellowstone_grpc_client;
pub use yellowstone_grpc_proto;

// Internal protobuf modules
pub mod shared {
    tonic::include_proto!("shared");
}

pub mod shredstream_proto {
    tonic::include_proto!("shredstream");
}

// Re-export commonly used types for convenience
// Re-export error types
pub use block_marker::{
    classify_block_marker, decode_block_component, BlockComponentPayload, BlockMarkerKind,
};
pub use entries::{decode_entries, decode_transaction};
pub use error::SolanaStreamError;
// `BlockComponentPayload::BlockMarker` exposes `solana_entry` types such as
// `VersionedBlockMarker`; re-export the crate so they need no extra dependency.
pub use solana_entry;
pub use solana_entry::entry::Entry;
pub use solana_transaction::versioned::VersionedTransaction;
// Re-export shredstream gRPC, QUIC, and unified filter builders
pub use shredstream::{
    ShredsFilter, ShredsQuicBuilder, ShredsQuicClient, ShredsQuicDelivery,
    ShredsQuicEndpointBuilder, ShredsQuicError, ShredsQuicSubscribeAck, ShredsQuicSubscription,
    ShredsQuicTransaction, ShredsQuicTxFormat, ShredsTxFilter, ShredstreamClient, SHREDS_QUIC_ALPN,
    SHREDS_QUIC_DEFAULT_PORT,
};
pub use transport::{
    tune_geyser_grpc_builder, tune_grpc_endpoint, HIGH_THROUGHPUT_GRPC_WINDOW_BYTES,
};
// Re-export UDP receiver
#[cfg(feature = "udp")]
pub use shreds_udp::{
    deshred_shreds_to_component, deshred_shreds_to_entries, UdpDatagram, UdpShredReceiver,
};

// Shredstream protobuf exports
pub use shredstream_proto::{
    CommitmentLevel, SubscribeEntriesRequest, SubscribeRequestFilterAccounts,
    SubscribeRequestFilterAccountsFilter, SubscribeRequestFilterAccountsFilterLamports,
    SubscribeRequestFilterAccountsFilterMemcmp, SubscribeRequestFilterSlots,
    SubscribeRequestFilterTransactions,
};

pub use yellowstone_grpc_client::{GeyserGrpcClient, GeyserGrpcClientError, Interceptor};
// `subscribe_with_reconnect`, the recommended way to stream Geyser updates.
pub use yellowstone_grpc_client::{
    Backoff as GeyserBackoff, BankRef as GeyserBankRef, Disconnected as GeyserDisconnected,
    ReconnectConfig as GeyserReconnectConfig, ReconnectEvent as GeyserReconnectEvent,
    ReconnectPolicy as GeyserReconnectPolicy, ReconnectStream as GeyserReconnectStream,
    RECONNECT_FILTER_KEY as GEYSER_RECONNECT_FILTER_KEY,
};

// Geyser protobuf exports with clear prefixes
pub use yellowstone_grpc_proto::cuckoo::{
    CompressedAccountFilterSet as GeyserCompressedAccountFilterSet,
    CuckooBuildError as GeyserCuckooBuildError, CuckooFilter as GeyserCuckooFilter,
    TableFullError as GeyserCuckooTableFullError,
    YellowstoneHasherBuilder as GeyserYellowstoneHasherBuilder,
};
pub use yellowstone_grpc_proto::{
    geyser::{
        subscribe_update::UpdateOneof as GeyserUpdateOneof,
        CuckooFilter as GeyserCuckooFilterMessage,
        CuckooHashAlgorithm as GeyserCuckooHashAlgorithm, SlotStatus as GeyserSlotStatus,
        SubscribeDeshredRequest as GeyserSubscribeDeshredRequest,
        SubscribeRequestFilterDeshredTransactions as GeyserSubscribeRequestFilterDeshredTransactions,
        SubscribeUpdateBlock as GeyserUpdateBlock,
        SubscribeUpdateBlockFooter as GeyserUpdateBlockFooter,
        SubscribeUpdateBlockMeta as GeyserUpdateBlockMeta,
        SubscribeUpdateDeshred as GeyserSubscribeUpdateDeshred,
        SubscribeUpdateDeshredTransaction as GeyserSubscribeUpdateDeshredTransaction,
        SubscribeUpdateDeshredTransactionInfo as GeyserSubscribeUpdateDeshredTransactionInfo,
        SubscribeUpdateDeshredUpdateParent as GeyserSubscribeUpdateDeshredUpdateParent,
        SubscribeUpdateSlot as GeyserUpdateSlot,
        TokenAccountExpansionControlFlag as GeyserTokenAccountExpansionControlFlag,
    },
    prelude::{
        geyser_client::GeyserClient as GeyserGrpcInnerClient,
        subscribe_request_filter_accounts_filter::Filter as GeyserAccountsFilterEnum,
        subscribe_request_filter_accounts_filter_lamports::Cmp as GeyserLamportsCmp,
        subscribe_request_filter_accounts_filter_memcmp::Data as GeyserMemcmpData,
        CommitmentLevel as GeyserCommitmentLevel, SubscribeRequest as GeyserSubscribeRequest,
        SubscribeRequestAccountsDataSlice as GeyserAccountsDataSlice,
        SubscribeRequestFilterAccounts as GeyserSubscribeRequestFilterAccounts,
        SubscribeRequestFilterAccountsFilter as GeyserSubscribeRequestFilterAccountsFilter,
        SubscribeRequestFilterAccountsFilterLamports as GeyserSubscribeRequestFilterAccountsFilterLamports,
        SubscribeRequestFilterAccountsFilterMemcmp as GeyserSubscribeRequestFilterAccountsFilterMemcmp,
        SubscribeRequestFilterBlockFooter as GeyserSubscribeRequestFilterBlockFooter,
        SubscribeRequestFilterBlocks as GeyserSubscribeRequestFilterBlocks,
        SubscribeRequestFilterBlocksMeta as GeyserSubscribeRequestFilterBlocksMeta,
        SubscribeRequestFilterEntry as GeyserSubscribeRequestFilterEntry,
        SubscribeRequestFilterSlots as GeyserSubscribeRequestFilterSlots,
        SubscribeRequestFilterTransactions as GeyserSubscribeRequestFilterTransactions,
        SubscribeRequestPing as GeyserSubscribeRequestPing,
        SubscribeUpdate as GeyserSubscribeUpdate,
        SubscribeUpdateAccountInfo as GeyserSubscribeUpdateAccountInfo,
        SubscribeUpdateEntry as GeyserSubscribeUpdateEntry,
        SubscribeUpdateEntryUpdateParent as GeyserUpdateEntryUpdateParent,
        SubscribeUpdateTransactionInfo as GeyserSubscribeUpdateTransactionInfo,
    },
    prost::Message as GeyserMessage,
};

pub type Result<T> = std::result::Result<T, SolanaStreamError>;
