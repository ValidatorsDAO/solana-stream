//! The options of the official Node.js client, with its defaults.

use std::time::Duration;

use napi::{Error, Result, Status};
use napi_derive::napi;
use solana_stream_sdk::{
    yellowstone_grpc_client::{
        Backoff, ClientTlsConfig, GeyserGrpcBuilder, ReconnectConfig, ReconnectPolicy,
    },
    yellowstone_grpc_proto::tonic::codec::CompressionEncoding,
};

use super::failed;

/// Times are in milliseconds, sizes in bytes.
#[napi(object, object_to_js = false)]
#[derive(Default)]
pub struct GeyserChannelOptions {
    pub grpc_connect_timeout: Option<u32>,
    pub grpc_buffer_size: Option<u32>,
    pub grpc_http2_keep_alive_interval: Option<u32>,
    pub grpc_initial_connection_window_size: Option<u32>,
    pub grpc_initial_stream_window_size: Option<u32>,
    pub grpc_keep_alive_timeout: Option<u32>,
    pub grpc_tcp_keepalive: Option<u32>,
    pub grpc_timeout: Option<u32>,
    pub grpc_max_decoding_message_size: Option<u32>,
    pub grpc_max_encoding_message_size: Option<u32>,
    /// 0 is gzip, 1 is zstd.
    pub grpc_default_compression_algorithm: Option<u32>,
    pub grpc_set_x_request_snapshot: Option<bool>,
    pub grpc_http2_adaptive_window: Option<bool>,
    pub grpc_keep_alive_while_idle: Option<bool>,
    pub grpc_tcp_nodelay: Option<bool>,
}

#[napi(object, object_to_js = false)]
pub struct GeyserReconnectBackoff {
    pub initial_interval_ms: Option<u32>,
    pub multiplier: Option<f64>,
    pub max_retries: Option<u32>,
}

/// How `subscribeWithReconnect` reconnects.
#[napi(object, object_to_js = false)]
pub struct GeyserReconnectOptions {
    pub backoff: Option<GeyserReconnectBackoff>,
    #[napi(ts_type = "'NoReplay' | 'Replay'")]
    pub policy: Option<String>,
    /// How many slots before the last confirmed one `Replay` starts. Default: 0.
    pub slots_behind: Option<u32>,
    /// Refused, as by the official client.
    pub enabled: Option<bool>,
    /// Refused, as by the official client.
    pub slot_retention: Option<u32>,
}

/// The official client repeats the reason as the cause, and an application can read either.
pub fn invalid(reason: &str) -> Error {
    let mut error = Error::new(Status::InvalidArg, reason.to_owned());
    error.set_cause(Error::new(Status::InvalidArg, reason.to_owned()));
    error
}

pub fn builder(
    endpoint: String,
    x_token: Option<String>,
    options: Option<GeyserChannelOptions>,
    reconnect: Option<GeyserReconnectOptions>,
) -> Result<GeyserGrpcBuilder> {
    let options = options.unwrap_or_default();
    let ms = |value: Option<u32>| value.map(|value| Duration::from_millis(value.into()));
    let tls = endpoint.starts_with("https://");
    let mut builder = GeyserGrpcBuilder::from_shared(endpoint)
        .map_err(|e| {
            failed(
                Status::InvalidArg,
                "invalid gRPC endpoint configuration",
                &e,
            )
        })?
        .x_token(x_token)
        .map_err(|e| failed(Status::InvalidArg, "invalid x-token configuration", &e))?
        .connect_timeout(ms(options.grpc_connect_timeout).unwrap_or(Duration::from_secs(10)))
        .timeout(ms(options.grpc_timeout).unwrap_or(Duration::from_secs(30)))
        .buffer_size(options.grpc_buffer_size.map(|size| size as usize))
        .initial_stream_window_size(options.grpc_initial_stream_window_size.unwrap_or(4 << 20))
        .initial_connection_window_size(
            options
                .grpc_initial_connection_window_size
                .unwrap_or(8 << 20),
        )
        .max_decoding_message_size(
            options.grpc_max_decoding_message_size.unwrap_or(1 << 30) as usize
        )
        .max_encoding_message_size(
            options.grpc_max_encoding_message_size.unwrap_or(32 << 20) as usize
        )
        .http2_adaptive_window(options.grpc_http2_adaptive_window.unwrap_or(true))
        .tcp_nodelay(options.grpc_tcp_nodelay.unwrap_or(true))
        .tcp_keepalive(ms(options.grpc_tcp_keepalive))
        .set_x_request_snapshot(options.grpc_set_x_request_snapshot.unwrap_or(false));
    if tls {
        builder = builder
            .tls_config(ClientTlsConfig::new().with_enabled_roots())
            .map_err(|e| {
                failed(
                    Status::InvalidArg,
                    "invalid TLS configuration for gRPC endpoint",
                    &e,
                )
            })?;
    }

    if let Some(interval) = ms(options.grpc_http2_keep_alive_interval) {
        builder = builder.http2_keep_alive_interval(interval);
    }

    if let Some(timeout) = ms(options.grpc_keep_alive_timeout) {
        builder = builder.keep_alive_timeout(timeout);
    }

    if let Some(enabled) = options.grpc_keep_alive_while_idle {
        builder = builder.keep_alive_while_idle(enabled);
    }

    if let Some(algorithm) = options.grpc_default_compression_algorithm {
        let encoding = match algorithm {
            0 => CompressionEncoding::Gzip,
            1 => CompressionEncoding::Zstd,
            _ => {
                return Err(invalid(
                    "invalid grpcDefaultCompressionAlgorithm: expected 0 or 1",
                ))
            }
        };
        builder = builder
            .send_compressed(encoding)
            .accept_compressed(encoding);
    }

    if let Some(reconnect) = reconnect {
        builder = builder.set_reconnect_config(reconnect.into_config()?);
    }
    Ok(builder)
}

impl GeyserReconnectOptions {
    fn into_config(self) -> Result<ReconnectConfig> {
        if self.enabled.is_some() || self.slot_retention.is_some() {
            return Err(invalid(concat!(
                "reconnect.enabled and slotRetention are unsupported; ",
                "use subscribeWithReconnect() with backoff, policy and slotsBehind",
            )));
        }
        let policy = match (self.policy.as_deref(), self.slots_behind) {
            (Some("NoReplay"), None) => ReconnectPolicy::NoReplay,
            (Some("NoReplay"), Some(_)) => {
                return Err(invalid(
                    "reconnect.slotsBehind only applies to the Replay policy",
                ))
            }
            (Some("Replay") | None, slots) => ReconnectPolicy::Replay {
                slots_behind: slots.unwrap_or_default().into(),
            },
            _ => {
                return Err(invalid(
                    "invalid reconnect.policy: expected NoReplay or Replay",
                ))
            }
        };
        let config = ReconnectConfig::default().with_policy(policy);
        let Some(backoff) = self.backoff else {
            return Ok(config);
        };
        let default = config.backoff.clone();
        let multiplier = backoff.multiplier.unwrap_or(default.multiplier);
        if !multiplier.is_finite() || multiplier < 1.0 {
            return Err(invalid(
                "invalid reconnect.backoff.multiplier: expected a finite number >= 1",
            ));
        }
        let interval = backoff.initial_interval_ms;
        Ok(config.with_backoff(Backoff::new(
            interval.map_or(default.initial_interval, |ms| {
                Duration::from_millis(ms.into())
            }),
            multiplier,
            backoff.max_retries.unwrap_or(default.max_retries),
        )))
    }
}
