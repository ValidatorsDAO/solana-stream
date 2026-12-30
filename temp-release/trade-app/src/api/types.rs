use serde::{Deserialize, Serialize};


#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct PartialTradeConfig {
    pub buy_amount_lamports: Option<u64>,
    pub sell_multiplier: Option<f64>,
    pub slippage_bps: Option<u64>,
    pub max_positions: Option<usize>,
    pub min_pool_sol_lamports: Option<u64>,
    pub sell_timeout_secs: Option<u64>,
    pub exit_pool_sol_lamports: Option<u64>,
    pub auto_loop: Option<bool>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct StartResponse {
    pub started: bool,
    pub already_running: bool,
    pub message: String,
    pub wallet_pubkey: Option<String>,
    pub balance_sol: Option<f64>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct StatusResponse {
    pub running: bool,
    pub grpc_streaming: bool,
    pub active_positions: usize,
    pub wallet_balance: Option<f64>,
    pub phase: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct WatchAddressBody {
    pub address: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct WalletResponse {
    pub pubkey: Option<String>,
    pub balance_sol: Option<f64>,
    pub message: String,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct LogsQuery {
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct TradeHistoryQuery {
    pub limit: Option<usize>,
    pub offset: Option<usize>,
    /// Filter by action: "Buy" or "Sell"
    pub action: Option<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct TradeHistoryResponse {
    pub trades: Vec<serde_json::Value>,
    pub total: usize,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct ProfitPair {
    pub pool: String,
    pub base_mint: String,
    pub buy_sol: f64,
    pub sell_sol: f64,
    pub profit_sol: f64,
    pub profit_pct: f64,
    pub buy_tx: Option<String>,
    pub sell_tx: Option<String>,
    pub buy_time: String,
    pub sell_time: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct ProfitResponse {
    pub pairs: Vec<ProfitPair>,
    pub total_profit_sol: f64,
    pub total_buys: usize,
    pub total_sells: usize,
}

// ─── Handlers ────────────────────────────────────────────────────────────────
