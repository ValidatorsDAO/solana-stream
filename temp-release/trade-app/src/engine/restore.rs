use super::rpc::fetch_token_balance_with_retry;
use super::{deserialize_pool_lenient, sell::check_and_sell_positions};
use crate::i18n;
use crate::state::{AppState, Position, PositionStatus};
use chrono::Utc;
use log::{info, warn};
use solana_commitment_config::CommitmentConfig;
use solana_rpc_client::nonblocking::rpc_client::RpcClient;
use solana_sdk::signer::Signer;
use std::sync::Arc;
use tokio::sync::RwLock;
use uuid::Uuid;

pub async fn restore_positions_from_wallet(
    state: Arc<RwLock<AppState>>,
    rpc_client: Arc<RpcClient>,
    send_rpc_client: Arc<RpcClient>,
    adapter: Option<&str>,
) -> anyhow::Result<()> {
    let owner = state.read().await.wallet.as_ref()
        .ok_or_else(|| anyhow::anyhow!("No wallet loaded for position restore"))?.pubkey();
    let positions = crate::discovery::discover(&rpc_client, owner, adapter).await?;
    for holding in &positions {
        for vault in &holding.vaults {
            fetch_token_balance_with_retry(&rpc_client, vault).await
                .map_err(|_| anyhow::anyhow!("Could not read the reserve balance for pool {}", holding.pool))?;
        }
    }
    let count = positions.len();
    for position in positions {
        restore_single_position(&state, &rpc_client, &send_rpc_client, position).await;
    }
    info!("Position restore complete: {} positions restored", count);
    Ok(())
}

async fn restore_single_position(
    state: &Arc<RwLock<AppState>>,
    rpc_client: &Arc<RpcClient>,
    send_rpc_client: &Arc<RpcClient>,
    holding: crate::discovery::Holding,
) {
    let crate::discovery::Holding {
        pool: pool_address, mint: token_mint, amount: token_amount, program: quote_token_program, ..
    } = holding;
    // For restored positions we don't know the original buy price.
    // Set buy_price = 1 so sell triggers quickly on the next sell check.
    // Note: extremely high sell_multiplier values can still delay exit after
    // restore, because current_value must satisfy buy_price * multiplier.
    let current_value: u64 = 1;

    let position_id = Uuid::new_v4().to_string();
    let position = Position {
        id: position_id.clone(),
        pool: pool_address,
        base_mint: token_mint,
        buy_price_lamports: current_value, // current value as baseline
        base_amount: token_amount,
        bought_at: Utc::now(),
        status: PositionStatus::Active,
        total_sell_lamports: 0,
        quote_token_program,
    };

    info!(
        "Restored position: pool={} mint={} amount={} est_value={} lamports",
        pool_address, token_mint, token_amount, current_value
    );

    let sell_multiplier = {
        let mut s = state.write().await;
        s.positions.insert(position_id.clone(), position);
        s.push_notification(
            pool_address,
            token_mint,
            i18n::position_restored(token_amount, current_value),
        );
        s.config.sell_multiplier
    };

    // Spawn sell monitor loop (same as post-buy)
    let state_sell = state.clone();
    let rpc_sell = rpc_client.clone();
    let send_rpc_sell = send_rpc_client.clone();
    tokio::spawn(async move {
        info!("Sell monitor started for restored position pool {} (target {}x)", pool_address, sell_multiplier);
        let mut poll_count: u64 = 0;
        loop {
            tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
            poll_count += 1;
            if poll_count <= 3 || poll_count % 60 == 0 {
                info!("Sell monitor poll #{} for pool {}", poll_count, pool_address);
            }

            let still_active = {
                let s = state_sell.read().await;
                s.positions.values().any(|p| {
                    p.pool == pool_address && p.status == PositionStatus::Active
                })
            };
            if !still_active {
                info!("Sell monitor exiting for restored pool {} (position no longer active)", pool_address);
                break;
            }

            let pool_account = match rpc_sell
                .get_account_with_commitment(
                    &pool_address,
                    CommitmentConfig::confirmed(),
                )
                .await
            {
                Ok(resp) => match resp.value {
                    Some(a) => a,
                    None => {
                        warn!("Sell monitor: pool account not found for {}", pool_address);
                        continue;
                    }
                },
                Err(e) => {
                    warn!("Sell monitor: RPC error fetching pool {}: {:?}", pool_address, e);
                    continue;
                }
            };
            let pool_data = match deserialize_pool_lenient(&pool_account.data) {
                Ok(p) => p,
                Err(e) => {
                    warn!("Sell monitor: pool deserialize failed for {}: {:?}", pool_address, e);
                    continue;
                }
            };

            let quote_reserves = match fetch_token_balance_with_retry(
                &rpc_sell, &pool_data.pool_quote_token_account,
            ).await {
                Ok(b) => b,
                Err(e) => {
                    warn!("Sell monitor: quote reserves fetch failed: {:?}", e);
                    continue;
                }
            };
            let base_reserves = match fetch_token_balance_with_retry(
                &rpc_sell, &pool_data.pool_base_token_account,
            ).await {
                Ok(b) => b,
                Err(e) => {
                    warn!("Sell monitor: base reserves fetch failed: {:?}", e);
                    continue;
                }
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

