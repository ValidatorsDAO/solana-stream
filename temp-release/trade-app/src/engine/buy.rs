use super::buy_tx::{execute_buy_tx, BuyPlan};
use super::rpc::{
    fetch_pool_account_with_retry, fetch_token_balance_with_retry, push_error_log,
    push_error_log_with_webhook,
};
use super::{
    deserialize_pool_lenient, FEE_RECIPIENT_COUNT, POOL_FETCH_RETRIES,
    POOL_FETCH_RETRY_DELAY_MS, TX_FEE_RESERVE,
};
use crate::i18n;
use crate::state::{AppState, TradeAction, TradeLog};
use crate::wallet::keypair_from_bytes;
use crate::webhook::notify_discord;
use chrono::Utc;
use log::{error, info, warn};
use rand::Rng;
use solana_rpc_client::nonblocking::rpc_client::RpcClient;
use solana_sdk::pubkey::Pubkey;
use solana_sdk::signer::Signer;
use std::sync::Arc;
use tokio::sync::RwLock;
use ultima_swap_pumpfun as pumpswap;
use uuid::Uuid;

/// Process a detected create_pool event. Performs a buy if conditions are met.
pub async fn handle_new_pool(
    pool_address: Pubkey,
    base_mint: Pubkey,
    state: Arc<RwLock<AppState>>,
    rpc_client: Arc<RpcClient>,
    send_rpc_client: Arc<RpcClient>,
) {
    // Read config first (needed for min_pool_sol check before notification).
    let (
        running,
        max_positions,
        buy_amount_lamports,
        slippage_bps,
        sell_multiplier,
        min_pool_sol,
        webhook_url,
        wallet_bytes,
    ) = {
        let s = state.read().await;
        let wallet_bytes = s.wallet.as_ref().map(|kp| kp.to_bytes().to_vec());
        (
            s.running,
            s.config.max_positions,
            s.config.buy_amount_lamports,
            s.config.slippage_bps,
            s.config.sell_multiplier,
            s.config.min_pool_sol_lamports,
            s.webhook_url.clone(),
            wallet_bytes,
        )
    };

    if !running {
        return;
    }

    {
        let s = state.read().await;
        if s.active_position_count() >= max_positions {
            warn!(
                "Max positions ({}) reached, skipping pool {}",
                max_positions, pool_address
            );
            return;
        }
    }

    let wallet_bytes = match wallet_bytes {
        Some(b) => b,
        None => {
            error!("No wallet loaded, cannot buy");
            return;
        }
    };

    let keypair = match keypair_from_bytes(&wallet_bytes) {
        Ok(kp) => kp,
        Err(e) => {
            error!("Keypair error: {:?}", e);
            return;
        }
    };

    let balance = match rpc_client.get_balance(&keypair.pubkey()).await {
        Ok(b) => b,
        Err(e) => {
            error!("Failed to fetch balance: {:?}", e);
            return;
        }
    };

    if balance < buy_amount_lamports + TX_FEE_RESERVE {
        let needed = buy_amount_lamports + TX_FEE_RESERVE;
        let wallet_pubkey = keypair.pubkey();
        let error_msg = format!(
            "Insufficient balance: {} lamports (need {})",
            balance, needed
        );
        error!("{}", error_msg);
        {
            let mut s = state.write().await;
            s.push_log(TradeLog {
                id: Uuid::new_v4().to_string(),
                timestamp: Utc::now(),
                action: TradeAction::Error,
                pool: pool_address,
                base_mint,
                amount_sol: buy_amount_lamports as f64 / 1e9,
                amount_tokens: 0,
                tx_signature: None,
                error: Some(error_msg.clone()),
                message: None,
            });
        }
        if let Some(url) = webhook_url.clone() {
            let discord_msg = i18n::insufficient_balance(
                &pool_address.to_string(),
                &base_mint.to_string(),
                &wallet_pubkey.to_string(),
                balance as f64 / 1e9,
                needed as f64 / 1e9,
            );
            tokio::spawn(async move { notify_discord(&url, &discord_msg).await });
        }
        return;
    }

    // Fetch pool account data with retries at confirmed commitment.
    // Geyser delivers create_pool before finalized confirmation, so we use confirmed.
    let pool_account = match fetch_pool_account_with_retry(&rpc_client, pool_address).await {
        Ok(a) => a,
        Err(e) => {
            push_error_log(
                &state,
                pool_address,
                base_mint,
                buy_amount_lamports,
                format!(
                    "Fetch pool failed after {} retries ({} ms delay): {:?}",
                    POOL_FETCH_RETRIES, POOL_FETCH_RETRY_DELAY_MS, e,
                ),
            )
            .await;
            return;
        }
    };

    let pool_data = match deserialize_pool_lenient(&pool_account.data) {
        Ok(p) => p,
        Err(e) => {
            push_error_log_with_webhook(
                &state,
                &webhook_url,
                pool_address,
                base_mint,
                buy_amount_lamports,
                format!("Deserialize pool failed: {:?}", e),
            )
            .await;
            return;
        }
    };

    // Fetch WSOL (base) vault first — needed for min_pool_sol check
    let base_vault_balance = match fetch_token_balance_with_retry(
        &rpc_client, &pool_data.pool_base_token_account,
    ).await {
        Ok(b) => b,
        Err(e) => {
            push_error_log_with_webhook(
                &state, &webhook_url, pool_address, base_mint, buy_amount_lamports,
                format!("Fetch base vault (WSOL) failed after retries: {:?}", e),
            ).await;
            return;
        }
    };

    // Check minimum pool SOL liquidity (base vault = WSOL)
    if base_vault_balance < min_pool_sol {
        info!(
            "Pool {} skipped: WSOL reserves {} < min_pool_sol {}",
            pool_address, base_vault_balance, min_pool_sol
        );
        return;
    }

    let quote_vault_balance = match fetch_token_balance_with_retry(
        &rpc_client, &pool_data.pool_quote_token_account,
    ).await {
        Ok(b) => b,
        Err(e) => {
            push_error_log_with_webhook(
                &state, &webhook_url, pool_address, base_mint, buy_amount_lamports,
                format!("Fetch quote vault (graduated) failed after retries: {:?}", e),
            ).await;
            return;
        }
    };

    // Notify via webhook + record in logs
    {
        let mut s = state.write().await;
        let pool_str = pool_address.to_string();
        let mint_str = base_mint.to_string();
        let sol = base_vault_balance as f64 / 1e9;
        let ts = Utc::now().to_rfc3339();
        let msg = i18n::pool_qualified_log(&pool_str, &mint_str, sol, &ts);
        s.push_notification(pool_address, base_mint, msg);
        if let Some(url) = &webhook_url {
            let discord_msg = i18n::pool_qualified_webhook(&pool_str, &mint_str, sol, &ts);
            let url = url.clone();
            tokio::spawn(async move {
                notify_discord(&url, &discord_msg).await;
            });
        }
    }

    // PumpSwap: base=WSOL, quote=graduated. We spend WSOL (base_in) to get graduated (quote_out).
    let base_amount_out = match pumpswap::quote_out_for_exact_base_in(
        base_vault_balance,    // WSOL reserves (base)
        quote_vault_balance,   // graduated reserves (quote)
        buy_amount_lamports,   // WSOL to spend (base_in)
        pumpswap::DEFAULT_FEE_BPS,
    ) {
        Ok(a) => a,
        Err(e) => {
            push_error_log(
                &state,
                pool_address,
                base_mint,
                buy_amount_lamports,
                format!("AMM math error: {:?}", e),
            )
            .await;
            return;
        }
    };

    let max_quote_in = match pumpswap::with_slippage_max(buy_amount_lamports, slippage_bps) {
        Ok(v) => v,
        Err(e) => {
            push_error_log(
                &state,
                pool_address,
                base_mint,
                buy_amount_lamports,
                format!("Slippage error: {:?}", e),
            )
            .await;
            return;
        }
    };

    let fee_idx = rand::thread_rng().gen_range(0..FEE_RECIPIENT_COUNT);


    execute_buy_tx(BuyPlan {
        pool_address,
        base_mint,
        pool_data,
        keypair,
        buy_amount_lamports,
        base_amount_out,
        max_quote_in,
        slippage_bps,
        sell_multiplier,
        fee_idx,
        webhook_url,
        state,
        rpc_client,
        send_rpc_client,
    })
    .await;
}
