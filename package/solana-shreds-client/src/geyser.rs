//! Geyser gRPC for the TypeScript SDK: the streams of the official client, read in batches.
//!
//! The official Node.js client goes from JavaScript to Rust and back for each update, and that
//! takes many times longer than decoding the update. Here one read takes every update that has
//! arrived. It does not wait for more, so a quiet stream delivers one at a time.

use futures::{StreamExt, TryStreamExt};
use napi::{bindgen_prelude::Buffer, Error, Result, Status};
use napi_derive::napi;
use prost::Message;
use solana_stream_sdk::{
    yellowstone_grpc_client::{GeyserGrpcClient, GeyserGrpcClientError, ReconnectEvent},
    yellowstone_grpc_proto::tonic::Request,
};

use crate::install_rustls_provider;
pub use options::{GeyserChannelOptions, GeyserReconnectOptions};
use stream::{Event, Sink};
pub use stream::GeyserStream;

mod options;
mod request;
mod stream;

/// A batch takes no more updates from this size on. What the application keeps of an update can
/// keep the whole batch in memory.
/// An error whose causes JavaScript sees as `cause`, as with the official client.
pub(super) fn failed(status: Status, reason: &str, error: &dyn std::error::Error) -> Error {
    fn cause(status: Status, error: &dyn std::error::Error) -> Error {
        let mut own = Error::new(status, error.to_string());
        if let Some(source) = error.source() {
            own.set_cause(cause(status, source));
        }
        own
    }
    let mut failure = Error::new(status, reason.to_owned());
    failure.set_cause(cause(status, error));
    failure
}

pub(super) fn decode<T: Message + Default>(request: &[u8]) -> Result<T> {
    T::decode(request).map_err(|error| failed(Status::InvalidArg, "invalid request", &error))
}

/// One connection to a Geyser endpoint.
#[napi]
pub struct GeyserConnection {
    client: GeyserGrpcClient,
}

#[napi]
impl GeyserConnection {
    #[napi(factory)]
    pub async fn connect(
        endpoint: String,
        x_token: Option<String>,
        channel_options: Option<GeyserChannelOptions>,
        reconnect_options: Option<GeyserReconnectOptions>,
    ) -> Result<Self> {
        install_rustls_provider();
        let builder = options::builder(endpoint, x_token, channel_options, reconnect_options)?;
        let client = builder.connect().await.map_err(|error| {
            let reason = "failed to connect to gRPC endpoint";
            failed(Status::GenericFailure, reason, &error)
        })?;
        Ok(Self { client })
    }

    /// Calls a method that has one answer, like `getSlot`. Both sides are protobuf messages.
    #[napi]
    pub async fn call(&self, method: String, request: Buffer) -> Result<Buffer> {
        let mut geyser = self.client.geyser.clone();
        macro_rules! answer {
            ($method:ident) => {
                match geyser.$method(Request::new(decode(&request)?)).await {
                    Ok(answer) => Ok(answer.into_inner().encode_to_vec().into()),
                    Err(status) => {
                        let error = GeyserGrpcClientError::from(status);
                        let reason = concat!(stringify!($method), " request failed");
                        Err(failed(Status::GenericFailure, reason, &error))
                    }
                }
            };
        }
        match method.as_str() {
            "getBlockHeight" => answer!(get_block_height),
            "getLatestBlockhash" => answer!(get_latest_blockhash),
            "getSlot" => answer!(get_slot),
            "getVersion" => answer!(get_version),
            "isBlockhashValid" => answer!(is_blockhash_valid),
            "ping" => answer!(ping),
            "subscribeReplayInfo" => answer!(subscribe_replay_info),
            _ => Err(Error::new(
                Status::InvalidArg,
                format!("no method {method}"),
            )),
        }
    }

    #[napi]
    pub async fn subscribe(&self, request: Option<Buffer>) -> Result<GeyserStream> {
        let request = request
            .map(|request| request::decode(&request))
            .transpose()?;
        let (sink, stream) =
            (self.client.clone().subscribe_with_request(request).await).map_err(|error| {
                let reason = "failed to open subscribe stream";
                failed(Status::GenericFailure, reason, &error)
            })?;
        let events = stream.map_ok(Event::Update).boxed();
        Ok(GeyserStream::new(Sink::Geyser(sink), events, "subscribe"))
    }

    /// Reconnects after a recoverable failure, as `reconnectOptions` say.
    #[napi]
    pub async fn subscribe_with_reconnect(&self, request: Option<Buffer>) -> Result<GeyserStream> {
        let request = request
            .map(|request| request::decode(&request))
            .transpose()?;
        let (sink, stream) = (self.client.clone().subscribe_with_reconnect(request).await)
            .map_err(|error| {
                let reason = "failed to open reconnect subscription";
                failed(Status::GenericFailure, reason, &error)
            })?;
        let events = stream.map_ok(|event| match event {
            ReconnectEvent::Update(update) => Event::Update(update),
            ReconnectEvent::Disconnected(disconnected) => Event::Disconnected(disconnected),
        });
        Ok(GeyserStream::new(
            Sink::Geyser(sink),
            events.boxed(),
            "reconnect",
        ))
    }

    #[napi]
    pub async fn subscribe_deshred(&self) -> Result<GeyserStream> {
        let (sink, stream) = (self.client.clone().subscribe_deshred().await).map_err(|error| {
            let reason = "failed to open deshred subscribe stream";
            failed(Status::GenericFailure, reason, &error)
        })?;
        let events = stream.map_ok(Event::Deshred).boxed();
        Ok(GeyserStream::new(Sink::Deshred(sink), events, "deshred"))
    }
}
