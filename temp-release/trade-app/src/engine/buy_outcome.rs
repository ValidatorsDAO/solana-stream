use super::rpc::{
    check_remaining_token_balance, confirm_transaction, fetch_token_balance_with_retry,
    push_error_log, push_error_log_with_webhook,
};
use super::{deserialize_pool_lenient, sell::check_and_sell_positions};
use crate::i18n;
use crate::state::{persist_trade_log_to_redis, AppState, Position, PositionStatus, TradeAction, TradeLog};
use crate::webhook::notify_discord;
use chrono::Utc;
use log::{info, warn};
use solana_rpc_client::nonblocking::rpc_client::RpcClient;
use solana_rpc_client_api::config::RpcSendTransactionConfig;
use solana_sdk::pubkey::Pubkey;
use solana_sdk::transaction::Transaction;
use std::sync::Arc;
use tokio::sync::RwLock;
use uuid::Uuid;

pub(super) struct BuySubmitCtx {
    pub(super) pool_address: Pubkey,
    pub(super) base_mint: Pubkey,
    pub(super) wallet_pubkey: Pubkey,
    pub(super) quote_token_program: Pubkey,
    pub(super) buy_amount_lamports: u64,
    pub(super) base_amount_out: u64,
    pub(super) sell_multiplier: f64,
    pub(super) webhook_url: Option<String>,
    pub(super) tx: Transaction,
    pub(super) state: Arc<RwLock<AppState>>,
    pub(super) rpc_client: Arc<RpcClient>,
    pub(super) send_rpc_client: Arc<RpcClient>,
}

pub(super) async fn submit_and_confirm_buy(ctx: BuySubmitCtx) {
    let BuySubmitCtx {
        pool_address,
        base_mint,
        wallet_pubkey,
        quote_token_program,
        buy_amount_lamports,
        base_amount_out,
        sell_multiplier,
        webhook_url,
        tx,
        state,
        rpc_client,
        send_rpc_client,
    } = ctx;

    let send_cfg = RpcSendTransactionConfig {
        skip_preflight: true,
        ..Default::default()
    };

    match send_rpc_client.send_transaction_with_config(&tx, send_cfg).await {
        Ok(sig) => {
            let sig_str = sig.to_string();
            info!("Buy tx sent: sig={} tokens={}", sig_str, base_amount_out);

            match confirm_transaction(&rpc_client, &sig, 30).await {
                Ok(true) => {
                    info!("Buy tx confirmed: sig={}", sig_str);

                    // Fetch actual token balance from wallet (AMM may give more than min estimate)
                    let actual_tokens = check_remaining_token_balance(
                        &rpc_client, &wallet_pubkey, &base_mint, &quote_token_program,
                    ).await;
                    let final_amount = if actual_tokens > 0 { actual_tokens } else { base_amount_out };

                    if actual_tokens != base_amount_out {
                        info!("Buy actual tokens: {} (estimated: {})", actual_tokens, base_amount_out);
                    }

                    let position_id = Uuid::new_v4().to_string();
                    let position = Position {
                        id: position_id.clone(),
                        pool: pool_address,
                        base_mint,
                        buy_price_lamports: buy_amount_lamports,
                        base_amount: final_amount,
                        bought_at: Utc::now(),
                        status: PositionStatus::Active,
                        total_sell_lamports: 0,
                        quote_token_program,
                    };
                    let log = TradeLog {
                        id: Uuid::new_v4().to_string(),
                        timestamp: Utc::now(),
                        action: TradeAction::Buy,
                        pool: pool_address,
                        base_mint,
                        amount_sol: buy_amount_lamports as f64 / 1e9,
                        amount_tokens: final_amount,
                        tx_signature: Some(sig_str.clone()),
                        error: None,
                        message: None,
                    };
                    let mut s = state.write().await;
                    s.positions.insert(position_id, position);
                    s.push_log(log.clone());

                    if let Some(ref client) = s.redis_client {
                        persist_trade_log_to_redis(client, &log);
                    }

                    // Discord: Buy Confirmed
                    if let Some(url) = &webhook_url {
                        let discord_msg = i18n::buy_confirmed(
                            &pool_address.to_string(),
                            &base_mint.to_string(),
                            buy_amount_lamports as f64 / 1e9,
                            final_amount,
                            &sig_str,
                        );
                        let url = url.clone();
                        tokio::spawn(async move { notify_discord(&url, &discord_msg).await });
                    }

                    // Spawn sell monitoring loop for this position.
                    drop(s);
                    let state_sell = state.clone();
                    let rpc_sell = rpc_client.clone();
                    let send_rpc_sell = send_rpc_client.clone();
                    tokio::spawn(async move {
                        info!("Sell monitor started for pool {} (target {}x)", pool_address, sell_multiplier);
                        loop {
                            tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
                            let still_active = {
                                let s = state_sell.read().await;
                                s.positions.values().any(|p| {
                                    p.pool == pool_address && p.status == PositionStatus::Active
                                })
                            };

                            if !still_active {
                                info!("Sell monitor exiting for pool {} (position no longer active)", pool_address);
                                break;
                            }

                            let pool_account = match rpc_sell
                                .get_account_with_commitment(
                                    &pool_address,
                                    solana_commitment_config::CommitmentConfig::confirmed(),
                                )
                                .await
                            {
                                Ok(resp) => match resp.value {
                                    Some(a) => a,
                                    None => continue,
                                },
                                Err(_) => continue,
                            };
                            let pool_data = match deserialize_pool_lenient(&pool_account.data) {
                                Ok(p) => p,
                                Err(_) => continue,
                            };
                            let quote_reserves = match fetch_token_balance_with_retry(
                                &rpc_sell, &pool_data.pool_quote_token_account,
                            ).await {
                                Ok(b) => b,
                                Err(_) => continue,
                            };
                            let base_reserves = match fetch_token_balance_with_retry(
                                &rpc_sell, &pool_data.pool_base_token_account,
                            ).await {
                                Ok(b) => b,
                                Err(_) => continue,
                            };
                            check_and_sell_positions(
                                state_sell.clone(),
                                rpc_sell.clone(),
                                send_rpc_sell.clone(),
                                pool_address,
                                quote_reserves,
                                base_reserves,
                            ).await;
                        }
                    });
                }
                Ok(false) => {
                    // Buy failed on-chain (slippage, etc). Only tx fee lost (~0.000005 SOL).
                    // Log internally but don't spam Discord.
                    push_error_log(
                        &state, pool_address, base_mint, buy_amount_lamports,
                        format!("Buy tx confirmed but failed on-chain: {}", sig_str),
                    ).await;
                }
                Err(timeout_msg) => {
                    warn!("{}", timeout_msg);
                    push_error_log_with_webhook(
                        &state, &webhook_url, pool_address, base_mint, buy_amount_lamports,
                        format!("Buy tx confirmation timeout (unknown status): {}", sig_str),
                    ).await;
                }
            }
        }
        Err(e) => {
            push_error_log_with_webhook(
                &state,
                &webhook_url,
                pool_address,
                base_mint,
                buy_amount_lamports,
                format!("Buy tx failed: {:?}", e),
            )
            .await;
        }
    }
}

