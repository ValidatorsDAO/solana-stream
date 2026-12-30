use super::types::*;
use super::{fire_notification, ApiContext};
use crate::i18n;
use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use serde::Deserialize;
use solana_sdk::signer::Signer;

#[utoipa::path(
    get,
    path = "/api/config",
    responses((status = 200, description = "Current trade configuration")),
    tag = "Config"
)]
pub(super) async fn get_config(State(ctx): State<ApiContext>) -> impl IntoResponse {
    let s = ctx.state.read().await;
    Json(s.config.clone())
}

/// Update trade configuration (partial update).
#[utoipa::path(
    put,
    path = "/api/config",
    request_body = PartialTradeConfig,
    responses((status = 200, description = "Updated trade configuration")),
    tag = "Config"
)]
pub(super) async fn put_config(
    State(ctx): State<ApiContext>,
    Json(body): Json<PartialTradeConfig>,
) -> impl IntoResponse {
    let mut s = ctx.state.write().await;
    if let Some(v) = body.buy_amount_lamports {
        s.config.buy_amount_lamports = v;
    }
    if let Some(v) = body.sell_multiplier {
        s.config.sell_multiplier = v;
    }
    if let Some(v) = body.slippage_bps {
        s.config.slippage_bps = v;
    }
    if let Some(v) = body.max_positions {
        s.config.max_positions = v;
    }
    if let Some(v) = body.min_pool_sol_lamports {
        s.config.min_pool_sol_lamports = v;
    }
    if let Some(v) = body.sell_timeout_secs {
        s.config.sell_timeout_secs = v;
    }
    if let Some(v) = body.exit_pool_sol_lamports {
        s.config.exit_pool_sol_lamports = v;
    }
    if let Some(v) = body.auto_loop {
        s.config.auto_loop = v;
    }
    Json(s.config.clone())
}

#[derive(Debug, Deserialize)]
pub(super) struct StartQuery {
    /// When set to "sell_only", skip balance check and only monitor for sell opportunities.
    mode: Option<String>,
}

/// Start auto-trading (requires sufficient wallet balance).
/// Pass `?mode=sell_only` to skip balance check and only sell existing positions.
#[utoipa::path(
    post,
    path = "/api/trade/start",
    params(("mode" = Option<String>, Query, description = "sell_only to skip balance check")),
    responses((status = 200, body = StartResponse)),
    tag = "Trade"
)]
pub(super) async fn post_trade_start(
    State(ctx): State<ApiContext>,
    Query(query): Query<StartQuery>,
) -> impl IntoResponse {
    let sell_only = query.mode.as_deref() == Some("sell_only");
    let (has_wallet, pubkey, buy_amount_lamports) = {
        let s = ctx.state.read().await;
        let pk = s.wallet.as_ref().map(|kp| kp.pubkey());
        (pk.is_some(), pk, s.config.buy_amount_lamports)
    };

    if !has_wallet {
        return (
            StatusCode::BAD_REQUEST,
            Json(StartResponse {
                started: false,
                already_running: false,
                message: "No wallet loaded.".to_string(),
                wallet_pubkey: None,
                balance_sol: None,
            }),
        );
    }

    let pubkey = pubkey.unwrap();
    let balance = match tokio::time::timeout(
        std::time::Duration::from_secs(3),
        ctx.rpc_client.get_balance(&pubkey),
    )
    .await
    {
        Ok(Ok(b)) => b,
        _ => 0,
    };
    let balance_sol = balance as f64 / 1e9;

    if !sell_only && balance < buy_amount_lamports + 10_000_000 {
        return (
            StatusCode::BAD_REQUEST,
            Json(StartResponse {
                started: false,
                already_running: false,
                message: format!(
                    "Insufficient funds. Send at least {:.4} SOL to {}",
                    (buy_amount_lamports + 10_000_000) as f64 / 1e9,
                    pubkey
                ),
                wallet_pubkey: Some(pubkey.to_string()),
                balance_sol: Some(balance_sol),
            }),
        );
    }

    let mut s = ctx.state.write().await;
    if s.running {
        return (
            StatusCode::OK,
            Json(StartResponse {
                started: true,
                already_running: true,
                message: i18n::trading_already_running(),
                wallet_pubkey: Some(pubkey.to_string()),
                balance_sol: Some(balance_sol),
            }),
        );
    }

    s.running = true;
    let msg = i18n::trading_started(
        &pubkey.to_string(),
        balance_sol,
        buy_amount_lamports as f64 / 1e9,
        s.config.sell_multiplier,
    );
    fire_notification(&mut s, &msg);
    (
        StatusCode::OK,
        Json(StartResponse {
            started: true,
            already_running: false,
            message: "Trading started.".to_string(),
            wallet_pubkey: Some(pubkey.to_string()),
            balance_sol: Some(balance_sol),
        }),
    )
}

/// Stop auto-trading.
#[utoipa::path(post, path = "/api/trade/stop", responses((status = 200)), tag = "Trade")]
pub(super) async fn post_trade_stop(State(ctx): State<ApiContext>) -> impl IntoResponse {
    let mut s = ctx.state.write().await;
    s.running = false;
    let positions = s.active_position_count();
    let msg = i18n::trading_stopped(positions);
    fire_notification(&mut s, &msg);
    Json(serde_json::json!({ "stopped": true }))
}

/// Get trade status (running, gRPC streaming, positions, balance).
#[utoipa::path(get, path = "/api/trade/status", responses((status = 200, body = StatusResponse)), tag = "Trade")]
pub(super) async fn get_trade_status(State(ctx): State<ApiContext>) -> impl IntoResponse {
    let (running, grpc_streaming, active, pubkey) = {
        let s = ctx.state.read().await;
        let pk = s.wallet.as_ref().map(|kp| kp.pubkey());
        (s.running, s.grpc_streaming, s.active_position_count(), pk)
    };

    let wallet_balance = if let Some(pk) = pubkey {
        match tokio::time::timeout(
            std::time::Duration::from_secs(3),
            ctx.rpc_client.get_balance(&pk),
        )
        .await
        {
            Ok(Ok(b)) => Some(b as f64 / 1e9),
            _ => None,
        }
    } else {
        None
    };

    let phase = if !grpc_streaming {
        "grpc_paused"
    } else if !running {
        "stopped"
    } else if active > 0 {
        "position_open"
    } else {
        "waiting_for_buy"
    };

    Json(StatusResponse {
        running,
        grpc_streaming,
        active_positions: active,
        wallet_balance,
        phase: phase.to_string(),
    })
}

