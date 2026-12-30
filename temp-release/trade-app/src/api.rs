use crate::state::AppState;
use crate::webhook::notify_discord;
use axum::{
    extract::{Request, State},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Router,
};
use scalar_api_reference::axum::router as scalar_router;
use solana_rpc_client::nonblocking::rpc_client::RpcClient;
use solana_sdk::pubkey::Pubkey;
use std::sync::Arc;

mod control;
mod history;
mod trade;
mod types;

pub use types::*;
use history::*;
use control::*;
use trade::*;
use tokio::sync::RwLock;
use tower_http::cors::{Any, CorsLayer};
use utoipa::OpenApi;

pub type SharedState = Arc<RwLock<AppState>>;

#[derive(Clone)]
pub struct ApiContext {
    pub state: SharedState,
    pub rpc_client: Arc<RpcClient>,
    pub api_token: Option<String>,
}

// ─── OpenAPI spec ────────────────────────────────────────────────────────────

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Trade App — PumpSwap Auto-Trading Bot",
        version = "1.0.0",
        description = "API for controlling the PumpSwap auto-trading bot via Geyser gRPC."
    ),
    paths(
        get_config,
        put_config,
        post_trade_start,
        post_trade_stop,
        get_trade_status,
        get_logs,
        get_trade_history,
        get_trade_by_id,
        get_profit,
        put_watch_address,
        get_wallet,
        post_grpc_start,
        post_grpc_stop,
    ),
    components(schemas(
        PartialTradeConfig,
        StartResponse,
        StatusResponse,
        WatchAddressBody,
        WalletResponse,
        TradeHistoryQuery,
        TradeHistoryResponse,
        ProfitPair,
        ProfitResponse,
    ))
)]
struct ApiDoc;

// ─── Router ──────────────────────────────────────────────────────────────────

/// Push a notification to logs + webhook (fire-and-forget).
pub fn build_router(
    state: SharedState,
    rpc_client: Arc<RpcClient>,
    api_token: Option<String>,
) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    let ctx = ApiContext {
        state,
        rpc_client,
        api_token,
    };

    // OpenAPI JSON endpoint + Scalar docs at /docs
    let openapi_json = ApiDoc::openapi()
        .to_pretty_json()
        .expect("valid openapi json");
    let scalar_config = serde_json::json!({
        "spec": { "content": openapi_json },
    });

    let api_router = Router::new()
        .route("/api/config", get(get_config))
        .route("/api/config", put(put_config))
        .route("/api/trade/start", post(post_trade_start))
        .route("/api/trade/stop", post(post_trade_stop))
        .route("/api/trade/status", get(get_trade_status))
        .route("/api/logs", get(get_logs))
        .route("/api/trades/history", get(get_trade_history))
        .route("/api/trades/profit", get(get_profit))
        .route("/api/trades/{id}", get(get_trade_by_id))
        .route("/api/watch-address", put(put_watch_address))
        .route("/api/wallet", get(get_wallet))
        .route("/api/grpc/start", post(post_grpc_start))
        .route("/api/grpc/stop", post(post_grpc_stop))
        .route(
            "/openapi.json",
            get(move || {
                let json = ApiDoc::openapi()
                    .to_pretty_json()
                    .expect("valid openapi json");
                async move { (StatusCode::OK, [("content-type", "application/json")], json) }
            }),
        )
        .route_layer(middleware::from_fn_with_state(ctx.clone(), auth_middleware))
        .with_state(ctx);

    Router::new()
        .merge(scalar_router("/docs", &scalar_config))
        .merge(api_router)
        .layer(cors)
}

/// Bearer token middleware. If API_TOKEN is set, require it on every request.
async fn auth_middleware(
    State(ctx): State<ApiContext>,
    headers: HeaderMap,
    request: Request,
    next: Next,
) -> Response {
    if let Some(expected_token) = &ctx.api_token {
        let auth_header = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let provided = auth_header.strip_prefix("Bearer ").unwrap_or("");
        if provided != expected_token {
            return (StatusCode::UNAUTHORIZED, "Invalid or missing API token").into_response();
        }
    }
    next.run(request).await
}

// ─── Schemas ─────────────────────────────────────────────────────────────────
fn fire_notification(state: &mut AppState, msg: &str) {
        state.push_notification(Pubkey::default(), Pubkey::default(), msg.to_string());
    if let Some(url) = &state.webhook_url {
        let url = url.clone();
        let discord_msg = msg.to_string();
        tokio::spawn(async move {
            notify_discord(&url, &discord_msg).await;
        });
    }
}
