use super::cleanup::burn_and_close_ata;
use super::rpc::{
    check_remaining_token_balance, confirm_transaction, fetch_actual_sol_change,
};
use super::maybe_auto_stop_after_cycle;
use crate::i18n;
use crate::state::{persist_trade_log_to_redis, AppState, Position, PositionStatus, TradeAction, TradeLog};
use crate::webhook::notify_discord;
use chrono::Utc;
use log::{error, info, warn};
use solana_rpc_client::nonblocking::rpc_client::RpcClient;
use solana_rpc_client_api::config::RpcSendTransactionConfig;
use solana_sdk::signer::{keypair::Keypair, Signer};
use solana_sdk::transaction::Transaction;
use solana_stream_sdk::redact::redact_urls;
use std::sync::Arc;
use tokio::sync::RwLock;
use uuid::Uuid;

pub(super) struct SellSubmitCtx {
    pub(super) id: String,
    pub(super) position: Position,
    pub(super) keypair: Keypair,
    pub(super) min_quote_out: u64,
    pub(super) tx: Transaction,
    pub(super) state: Arc<RwLock<AppState>>,
    pub(super) rpc_client: Arc<RpcClient>,
    pub(super) send_rpc_client: Arc<RpcClient>,
}

pub(super) async fn submit_and_confirm_sell(ctx: SellSubmitCtx) {
    let SellSubmitCtx {
        id,
        position,
        keypair,
        min_quote_out,
        tx,
        state,
        rpc_client,
        send_rpc_client,
    } = ctx;

let sell_cfg = RpcSendTransactionConfig {
    skip_preflight: true,
    ..Default::default()
};

match send_rpc_client.send_transaction_with_config(&tx, sell_cfg).await {
    Ok(sig) => {
        let sig_str = sig.to_string();
        info!("Sell tx sent for position {}: sig={}", id, sig_str);

        match confirm_transaction(&rpc_client, &sig, 30).await {
            Ok(true) => {
                info!("Sell tx confirmed for position {}: sig={}", id, sig_str);

                // Fetch actual SOL received (lamport delta for payer account[0])
                let actual_lamports = match fetch_actual_sol_change(&rpc_client, &sig).await {
                    Some(delta) if delta > 0 => delta as u64,
                    _ => min_quote_out,
                };

                let log = TradeLog {
                    id: Uuid::new_v4().to_string(),
                    timestamp: Utc::now(),
                    action: TradeAction::Sell,
                    pool: position.pool,
                    base_mint: position.base_mint,
                    amount_sol: actual_lamports as f64 / 1e9,
                    amount_tokens: position.base_amount,
                    tx_signature: Some(sig_str.clone()),
                    error: None,
                    message: None,
                };
                {
                    let mut s = state.write().await;

                    if let Some(p) = s.positions.get_mut(&id) {
                        p.total_sell_lamports += actual_lamports;
                    }
                    s.push_log(log.clone());

                    if let Some(ref client) = s.redis_client {
                        persist_trade_log_to_redis(client, &log);
                    }
                }

                // Check if tokens remain in wallet
                const DUST_THRESHOLD: u64 = 10_000;
                let remaining = check_remaining_token_balance(
                    &rpc_client, &keypair.pubkey(), &position.base_mint, &position.quote_token_program,
                ).await;

                if remaining > DUST_THRESHOLD {
                    // More tokens to sell — reset to Active for next sell cycle
                    info!("Position {} has {} remaining tokens after sell, resetting to Active", id, remaining);
                    let mut s = state.write().await;

                    if let Some(p) = s.positions.get_mut(&id) {
                        p.base_amount = remaining;
                        p.status = PositionStatus::Active;
                    }
                } else {
                    // All sold (or dust). Burn dust + close ATA + recover rent.
                    info!("Position {} sell complete, closing ATA (remaining dust: {})", id, remaining);
                    let (close_ok, _burn_sig) = burn_and_close_ata(
                        &rpc_client, &send_rpc_client, &keypair,
                        &position.base_mint, &position.quote_token_program,
                    ).await;

                    // Read cumulative totals for final notification
                    let (total_sell, webhook_url_final) = {
                        let mut s = state.write().await;
                        let ts = s.positions.get(&id).map(|p| p.total_sell_lamports).unwrap_or(0);

                        if let Some(p) = s.positions.get_mut(&id) {
                            p.status = if close_ok { PositionStatus::Closed } else { PositionStatus::Sold };
                        }
                        (ts, s.webhook_url.clone())
                    };

                    let buy_sol = position.buy_price_lamports as f64 / 1e9;
                    let sell_sol = total_sell as f64 / 1e9;
                    let profit_sol = sell_sol - buy_sol;
                    let profit_pct = if buy_sol > 0.0 { (profit_sol / buy_sol) * 100.0 } else { 0.0 };
                    let profit_sign = if profit_sol >= 0.0 { "+" } else { "" };
                    let emoji = if profit_sol >= 0.0 { "🟢" } else { "🔴" };

                    info!(
                        concat!(
                            "Position {} CLOSED: buy={:.6} SOL, ",
                            "total_sell={:.6} SOL, profit={}{:.6} SOL ({}{:.1}%)",
                        ),
                        id, buy_sol, sell_sol, profit_sign, profit_sol, profit_sign, profit_pct
                    );

                    if let Some(url) = webhook_url_final {
                        let discord_msg = i18n::trade_complete(
                            emoji,
                            &position.pool.to_string(),
                            &position.base_mint.to_string(),
                            profit_sign,
                            profit_sol,
                            profit_pct,
                            buy_sol,
                            sell_sol,
                            &sig_str,
                            close_ok,
                        );
                        tokio::spawn(async move { notify_discord(&url, &discord_msg).await });
                    }
                    maybe_auto_stop_after_cycle(&state).await;
                }
            }
            Ok(false) => {
                warn!("Sell tx failed on-chain for position {}: sig={}", id, sig_str);
                let webhook_url_sell = {
                    let mut s = state.write().await;

                    // Reset to Active so sell monitor can retry
                    if let Some(p) = s.positions.get_mut(&id) {
                        p.status = PositionStatus::Active;
                    }

                    let log = TradeLog {
                        id: Uuid::new_v4().to_string(),
                        timestamp: Utc::now(),
                        action: TradeAction::Error,
                        pool: position.pool,
                        base_mint: position.base_mint,
                        amount_sol: 0.0,
                        amount_tokens: position.base_amount,
                        tx_signature: Some(sig_str.clone()),
                        error: Some(format!("Sell tx failed on-chain: {}", sig_str)),
                        message: None,
                    };
                    s.push_log(log);
                    s.webhook_url.clone()
                };

                if let Some(url) = webhook_url_sell {
                    let discord_msg = i18n::sell_failed_onchain(&position.pool.to_string(), &sig_str);
                    tokio::spawn(async move { notify_discord(&url, &discord_msg).await });
                }
            }
            Err(timeout_msg) => {
                warn!("{}", timeout_msg);
                let webhook_url_sell = {
                    let mut s = state.write().await;

                    // Reset to Active so sell monitor can retry
                    if let Some(p) = s.positions.get_mut(&id) {
                        p.status = PositionStatus::Active;
                    }
                    s.webhook_url.clone()
                };

                if let Some(url) = webhook_url_sell {
                    let discord_msg = i18n::sell_tx_unknown(&position.pool.to_string(), &sig_str);
                    tokio::spawn(async move { notify_discord(&url, &discord_msg).await });
                }
            }
        }
    }
    Err(e) => {
        let err_msg = redact_urls(&format!("Sell tx send failed for position {}: {:?}", id, e));
        error!("{}", err_msg);
        let webhook_url_sell = {
            let mut s = state.write().await;

            // Reset to Active so sell monitor can retry
            if let Some(p) = s.positions.get_mut(&id) {
                p.status = PositionStatus::Active;
            }

            let log = TradeLog {
                id: Uuid::new_v4().to_string(),
                timestamp: Utc::now(),
                action: TradeAction::Error,
                pool: position.pool,
                base_mint: position.base_mint,
                amount_sol: 0.0,
                amount_tokens: position.base_amount,
                tx_signature: None,
                error: Some(err_msg.clone()),
                message: None,
            };
            s.push_log(log);
            s.webhook_url.clone()
        };

        if let Some(url) = webhook_url_sell {
            let discord_msg = i18n::sell_send_failed(&position.pool.to_string(), &err_msg);
            tokio::spawn(async move { notify_discord(&url, &discord_msg).await });
        }
    }
}
}
