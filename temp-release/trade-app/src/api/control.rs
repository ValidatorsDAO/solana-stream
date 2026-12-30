use super::types::*;
use super::{fire_notification, ApiContext};
use crate::i18n;
use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use solana_sdk::pubkey::Pubkey;
use solana_sdk::signer::Signer;
use std::str::FromStr;

/// Get trade logs (newest first).
#[utoipa::path(
    get,
    path = "/api/logs",
    params(
        ("limit" = Option<usize>, Query, description = "Max logs"),
        ("offset" = Option<usize>, Query, description = "Skip"),
    ),
    responses((status = 200, description = "Recent logs")),
    tag = "Logs"
)]
pub(super) async fn get_logs(
    State(ctx): State<ApiContext>,
    Query(query): Query<LogsQuery>,
) -> impl IntoResponse {
    let s = ctx.state.read().await;
    let limit = query.limit.unwrap_or(100).min(1000);
    let offset = query.offset.unwrap_or(0);
    let logs: Vec<_> = s
        .trade_logs
        .iter()
        .rev()
        .skip(offset)
        .take(limit)
        .cloned()
        .collect();
    Json(logs)
}

/// Update the watch address (AMM program to monitor).
#[utoipa::path(
    put,
    path = "/api/watch-address",
    request_body = WatchAddressBody,
    responses((status = 200)),
    tag = "Config"
)]
pub(super) async fn put_watch_address(
    State(ctx): State<ApiContext>,
    Json(body): Json<WatchAddressBody>,
) -> impl IntoResponse {
    match Pubkey::from_str(&body.address) {
        Ok(pubkey) => {
            let mut s = ctx.state.write().await;
            s.watch_address = pubkey;
            (
                StatusCode::OK,
                Json(serde_json::json!({ "watch_address": pubkey.to_string() })),
            )
        }
        Err(_) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": format!("Invalid address: {}", body.address) })),
        ),
    }
}

/// Get wallet info and balance.
#[utoipa::path(get, path = "/api/wallet", responses((status = 200, body = WalletResponse)), tag = "Wallet")]
pub(super) async fn get_wallet(State(ctx): State<ApiContext>) -> impl IntoResponse {
    let pubkey = {
        let s = ctx.state.read().await;
        s.wallet.as_ref().map(|kp| kp.pubkey())
    };

    match pubkey {
        Some(pk) => {
            let balance = match tokio::time::timeout(
                std::time::Duration::from_secs(3),
                ctx.rpc_client.get_balance(&pk),
            )
            .await
            {
                Ok(Ok(b)) => Some(b as f64 / 1e9),
                _ => None,
            };
            let message = if balance.unwrap_or(0.0) == 0.0 {
                format!("Wallet has no funds. Send SOL to {} to start trading.", pk)
            } else {
                "Wallet loaded.".to_string()
            };
            Json(serde_json::json!({
                "pubkey": pk.to_string(),
                "balance_sol": balance,
                "message": message,
            }))
        }
        None => Json(serde_json::json!({
            "pubkey": null,
            "balance_sol": null,
            "message": "No wallet found.",
        })),
    }
}

/// Start gRPC streaming (pool detection & notifications).
#[utoipa::path(post, path = "/api/grpc/start", responses((status = 200)), tag = "gRPC")]
pub(super) async fn post_grpc_start(State(ctx): State<ApiContext>) -> impl IntoResponse {
    let mut s = ctx.state.write().await;
    s.grpc_streaming = true;
    let msg = i18n::grpc_started();
    fire_notification(&mut s, &msg);
    Json(serde_json::json!({ "grpc_streaming": true }))
}

/// Stop gRPC streaming (pauses pool detection & notifications).
#[utoipa::path(post, path = "/api/grpc/stop", responses((status = 200)), tag = "gRPC")]
pub(super) async fn post_grpc_stop(State(ctx): State<ApiContext>) -> impl IntoResponse {
    let mut s = ctx.state.write().await;
    s.grpc_streaming = false;
    let msg = i18n::grpc_stopped();
    fire_notification(&mut s, &msg);
    Json(serde_json::json!({ "grpc_streaming": false }))
}

