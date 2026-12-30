use super::cleanup::burn_and_close_ata;
use super::sell_tx::{execute_sell_tx, SellPlan};
use super::{
    deserialize_pool_lenient, mark_position_status, maybe_auto_stop_after_cycle,
    FEE_RECIPIENT_COUNT,
};
use crate::i18n;
use crate::state::{persist_trade_log_to_redis, AppState, PositionStatus, TradeAction, TradeLog};
use crate::wallet::keypair_from_bytes;
use crate::webhook::notify_discord;
use chrono::Utc;
use log::{error, info};
use rand::Rng;
use solana_rpc_client::nonblocking::rpc_client::RpcClient;
use solana_sdk::pubkey::Pubkey;
use std::sync::Arc;
use tokio::sync::RwLock;
use ultima_swap_pumpfun as pumpswap;
use uuid::Uuid;

/// Check all active positions for sell targets.
pub async fn check_and_sell_positions(
    state: Arc<RwLock<AppState>>,
    rpc_client: Arc<RpcClient>,
    send_rpc_client: Arc<RpcClient>,
    pool_address: Pubkey,
    current_quote_reserves: u64,
    current_base_reserves: u64,
) {
    let (sell_multiplier, slippage_bps, sell_timeout_secs, exit_pool_sol_lamports, wallet_bytes) = {
        let s = state.read().await;
        let wb = s.wallet.as_ref().map(|kp| kp.to_bytes().to_vec());
        (
            s.config.sell_multiplier,
            s.config.slippage_bps,
            s.config.sell_timeout_secs,
            s.config.exit_pool_sol_lamports,
            wb,
        )
    };

    let wallet_bytes = match wallet_bytes {
        Some(b) => b,
        None => return,
    };

    // B2 fix: collect IDs, not indices.
    let ids_to_sell: Vec<String> = {
        let s = state.read().await;
        s.positions
            .values()
            .filter(|p| {
                if p.pool != pool_address || p.status != PositionStatus::Active {
                    return false;
                }
                let elapsed_secs = (Utc::now() - p.bought_at).num_seconds().max(0) as u64;
                let timed_out = sell_timeout_secs > 0 && elapsed_secs >= sell_timeout_secs;
                let low_liquidity = exit_pool_sol_lamports > 0 && current_base_reserves <= exit_pool_sol_lamports;

                // If already partially sold, always sell remaining (drain mode)
                if p.total_sell_lamports > 0 {
                    info!("Drain mode: position {} total_sell={}", p.id, p.total_sell_lamports);
                    return true;
                }
                // Forced retreat modes
                if timed_out || low_liquidity {
                    info!(
                        concat!(
                            "Forced exit: pos={} timed_out={} elapsed={}s ",
                            "low_liquidity={} base_r={} threshold={} amount={}",
                        ),
                        p.id,
                        timed_out,
                        elapsed_secs,
                        low_liquidity,
                        current_base_reserves,
                        exit_pool_sol_lamports,
                        p.base_amount,
                    );
                    return true;
                }
                // PumpSwap: base=WSOL, quote=graduated. We sell graduated (quote_in) for WSOL (base_out).
                let current_value = pumpswap::base_out_for_exact_quote_in(
                    current_base_reserves,   // WSOL reserves
                    current_quote_reserves,  // graduated token reserves
                    p.base_amount,           // our graduated tokens (quote_in)
                    pumpswap::DEFAULT_FEE_BPS,
                )
                .unwrap_or(0);
                let target = (p.buy_price_lamports as f64 * sell_multiplier) as u64;
                let should_sell = current_value >= target;
                if !should_sell {
                    info!("Sell check: pos={} val={} target={} base_r={} quote_r={} amount={}",
                        p.id, current_value, target, current_base_reserves, current_quote_reserves, p.base_amount);
                }
                should_sell
            })
            .map(|p| p.id.clone())
            .collect()
    };

    for id in ids_to_sell {
        // Mark as Selling.
        let position = {
            let mut s = state.write().await;
            match s.positions.get_mut(&id) {
                Some(p) => {
                    p.status = PositionStatus::Selling;
                    p.clone()
                }
                None => continue,
            }
        };

        let keypair = match keypair_from_bytes(&wallet_bytes) {
            Ok(kp) => kp,
            Err(e) => {
                error!("Keypair error: {:?}", e);
                continue;
            }
        };

        let fee_idx = rand::thread_rng().gen_range(0..FEE_RECIPIENT_COUNT);

        let pool_account = match rpc_client.get_account(&pool_address).await {
            Ok(a) => a,
            Err(e) => {
                error!("Fetch pool for sell failed: {:?}", e);
                mark_position_status(&state, &id, PositionStatus::Failed).await;
                continue;
            }
        };

        let pool_data = match deserialize_pool_lenient(&pool_account.data) {
            Ok(p) => p,
            Err(e) => {
                error!("Deserialize pool for sell failed: {:?}", e);
                mark_position_status(&state, &id, PositionStatus::Failed).await;
                continue;
            }
        };

        let elapsed_secs = (Utc::now() - position.bought_at).num_seconds().max(0) as u64;
        let timed_out = sell_timeout_secs > 0 && elapsed_secs >= sell_timeout_secs;
        let low_liquidity = exit_pool_sol_lamports > 0 && current_base_reserves <= exit_pool_sol_lamports;
        let forced_reason = if timed_out && low_liquidity {
            Some(format!("timeout {}s + low liquidity {:.6} SOL", elapsed_secs, current_base_reserves as f64 / 1e9))
        } else if timed_out {
            Some(format!("timeout {}s", elapsed_secs))
        } else if low_liquidity {
            Some(format!("low liquidity {:.6} SOL", current_base_reserves as f64 / 1e9))
        } else {
            None
        };

        // base_out_for_exact_quote_in: how much WSOL we get for our graduated tokens
        let min_quote_out = match pumpswap::base_out_for_exact_quote_in(
            current_base_reserves,   // WSOL reserves
            current_quote_reserves,  // graduated token reserves
            position.base_amount,    // our graduated tokens (quote_in)
            pumpswap::DEFAULT_FEE_BPS,
        ) {
            Ok(v) => pumpswap::with_slippage_min(v, slippage_bps).unwrap_or(0),
            Err(_) => continue,
        };

        // Skip dust / no-liquidity: if expected output is 0 lamports, burn + close ATA
        if min_quote_out == 0 {
            let retreat_reason = forced_reason.clone().unwrap_or_else(|| "dust / zero output".to_string());
            info!("Position {} retreat burn: {} — closing ATA", id, retreat_reason);
            let (close_ok, burn_sig) = burn_and_close_ata(
                &rpc_client, &send_rpc_client, &keypair,
                &position.base_mint, &position.quote_token_program,
            ).await;

            let buy_sol = position.buy_price_lamports as f64 / 1e9;
            let (total_sell, webhook_url_close, redis_client_opt) = {
                let mut s = state.write().await;
                let ts = s.positions.get(&id).map(|p| p.total_sell_lamports).unwrap_or(0);
                if let Some(p) = s.positions.get_mut(&id) {
                    p.status = if close_ok { PositionStatus::Closed } else { PositionStatus::Sold };
                }
                let note = TradeLog {
                    id: Uuid::new_v4().to_string(),
                    timestamp: Utc::now(),
                    action: TradeAction::Notification,
                    pool: position.pool,
                    base_mint: position.base_mint,
                    amount_sol: 0.0,
                    amount_tokens: position.base_amount,
                    tx_signature: None,
                    error: None,
                    message: Some(format!(
                        "Retreat burn: {} | ATA {}",
                        retreat_reason,
                        if close_ok { "closed" } else { "close failed" }
                    )),
                };
                s.push_log(note.clone());
                if let Some(ref client) = s.redis_client {
                    persist_trade_log_to_redis(client, &note);
                }
                (ts, s.webhook_url.clone(), s.redis_client.clone())
            };
            let _ = redis_client_opt; // keep shape explicit

            let sell_sol = total_sell as f64 / 1e9;
            let profit_sol = sell_sol - buy_sol;
            let profit_pct = if buy_sol > 0.0 { (profit_sol / buy_sol) * 100.0 } else { 0.0 };
            let profit_sign = if profit_sol >= 0.0 { "+" } else { "" };
            let emoji = if profit_sol >= 0.0 { "🟢" } else { "🔴" };
            if let Some(url) = webhook_url_close {
                let discord_msg = i18n::retreat_burn(
                    &position.pool.to_string(),
                    &position.base_mint.to_string(),
                    &retreat_reason,
                    emoji,
                    profit_sign,
                    profit_sol,
                    profit_pct,
                    buy_sol,
                    sell_sol,
                    close_ok,
                    burn_sig.as_deref(),
                );
                tokio::spawn(async move { notify_discord(&url, &discord_msg).await });
            }
            maybe_auto_stop_after_cycle(&state).await;
            continue;
        }
        execute_sell_tx(SellPlan {
            id,
            position,
            pool_address,
            pool_data,
            keypair,
            min_quote_out,
            fee_idx,
            state: state.clone(),
            rpc_client: rpc_client.clone(),
            send_rpc_client: send_rpc_client.clone(),
        })
        .await;
    }
}
