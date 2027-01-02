use super::{POOL_FETCH_RETRIES, POOL_FETCH_RETRY_DELAY_MS};
use crate::state::{AppState, TradeAction, TradeLog};
use crate::webhook::notify_discord;
use chrono::Utc;
use crate::i18n;
use log::{error, info, warn};
use solana_commitment_config::CommitmentConfig;
use solana_rpc_client::nonblocking::rpc_client::RpcClient;
use solana_sdk::pubkey::Pubkey;
use solana_signature::Signature;
use solana_stream_sdk::redact::redact_urls;
use solana_transaction_status::UiTransactionEncoding;
use std::{sync::Arc, time::Duration};
use tokio::{sync::RwLock, time::sleep};
use uuid::Uuid;

/// Confirm a transaction on-chain. Returns:
/// - Ok(true) if confirmed and successful
/// - Ok(false) if confirmed but failed (on-chain error)
/// - Err(msg) if timeout or RPC error
pub(super) async fn confirm_transaction(
    rpc_client: &RpcClient,
    sig: &Signature,
    max_polls: u32,
) -> Result<bool, String> {
    for _ in 0..max_polls {
        sleep(Duration::from_millis(500)).await;
        match rpc_client.get_signature_statuses(&[*sig]).await {
            Ok(resp) => {
                if let Some(Some(status)) = resp.value.first() {
                    if status.satisfies_commitment(CommitmentConfig::confirmed()) {
                        return Ok(status.err.is_none());
                    }
                }
            }
            Err(e) => {
                warn!("getSignatureStatuses error for {}: {:?}", sig, e);
            }
        }
    }
    Err(format!("Tx {} not confirmed after {} polls", sig, max_polls))
}

/// Fetch the actual SOL change for a wallet from a confirmed transaction.
/// Returns the lamport difference (post - pre) for account index 0 (fee payer).
pub(super) async fn fetch_actual_sol_change(rpc_client: &RpcClient, sig: &Signature) -> Option<i64> {
    match rpc_client.get_transaction_with_config(
        sig,
        solana_rpc_client_api::config::RpcTransactionConfig {
            encoding: Some(UiTransactionEncoding::Json),
            commitment: Some(CommitmentConfig::confirmed()),
            max_supported_transaction_version: Some(0),
        },
    ).await {
        Ok(tx) => {
            let meta = tx.transaction.meta?;
            // Account index 0 = fee payer (our wallet). This holds for
            // self-signed transactions; multi-signer TXs would need
            // explicit index lookup.
            let pre = *meta.pre_balances.first()?;
            let post = *meta.post_balances.first()?;
            Some(post as i64 - pre as i64)
        }
        Err(e) => {
            warn!("Failed to fetch tx details for {}: {:?}", sig, e);
            None
        }
    }
}


pub(super) async fn fetch_pool_account_with_retry(
    rpc_client: &RpcClient,
    pool_address: Pubkey,
) -> anyhow::Result<solana_sdk::account::Account> {
    let mut last_error = None;
    let commitment = CommitmentConfig::confirmed();

    for attempt in 0..POOL_FETCH_RETRIES {
        match rpc_client
            .get_account_with_commitment(&pool_address, commitment)
            .await
        {
            Ok(response) => {
                if let Some(account) = response.value {
                    if attempt > 0 {
                        info!(
                            "Pool account {} available after {} retries (~{} ms)",
                            pool_address,
                            attempt,
                            attempt as u64 * POOL_FETCH_RETRY_DELAY_MS,
                        );
                    }
                    return Ok(account);
                }
                // RPC returned null value — not yet visible at confirmed.
                last_error = Some(anyhow::anyhow!("AccountNotFound at confirmed: {}", pool_address));
            }
            Err(error) => {
                let is_not_found = format!("{error:?}").contains("AccountNotFound");
                last_error = Some(anyhow::anyhow!(error));
                if !is_not_found {
                    break; // Non-retryable error
                }
            }
        }
        if attempt + 1 < POOL_FETCH_RETRIES {
            sleep(Duration::from_millis(POOL_FETCH_RETRY_DELAY_MS)).await;
        }
    }

    Err(last_error.expect("retry loop must record last error"))
}

pub(super) async fn push_error_log(
    state: &Arc<RwLock<AppState>>,
    pool: Pubkey,
    base_mint: Pubkey,
    amount_lamports: u64,
    error_msg: String,
) {
    push_error_log_with_webhook(state, &None, pool, base_mint, amount_lamports, error_msg).await;
}

pub(super) async fn push_error_log_with_webhook(
    state: &Arc<RwLock<AppState>>,
    webhook_url: &Option<String>,
    pool: Pubkey,
    base_mint: Pubkey,
    amount_lamports: u64,
    error_msg: String,
) {
    // It goes to the API and to Discord, too.
    let error_msg = redact_urls(&error_msg);
    error!("{}", error_msg);
    let log = TradeLog {
        id: Uuid::new_v4().to_string(),
        timestamp: Utc::now(),
        action: TradeAction::Error,
        pool,
        base_mint,
        amount_sol: amount_lamports as f64 / 1e9,
        amount_tokens: 0,
        tx_signature: None,
        error: Some(error_msg.clone()),
        message: None,
    };
    let mut s = state.write().await;
    s.push_log(log);

    // Determine webhook: prefer explicit param, fall back to state.
    let url = webhook_url.as_ref().or(s.webhook_url.as_ref());
    if let Some(url) = url {
        let discord_msg = i18n::error_notify(&pool.to_string(), &base_mint.to_string(), &error_msg);
        let url = url.clone();
        tokio::spawn(async move { notify_discord(&url, &discord_msg).await });
    }
}

/// Fetch token account balance with retries at confirmed commitment.
pub(super) async fn fetch_token_balance_with_retry(
    rpc_client: &RpcClient,
    token_account: &Pubkey,
) -> anyhow::Result<u64> {
    let mut last_error = None;
    let commitment = CommitmentConfig::confirmed();
    for attempt in 0..POOL_FETCH_RETRIES {
        match rpc_client
            .get_token_account_balance_with_commitment(token_account, commitment)
            .await
        {
            Ok(response) => return Ok(response.value.amount.parse::<u64>().unwrap_or(0)),
            Err(e) => {
                let msg = format!("{e:?}");
                let is_not_found = msg.contains("could not find account") || msg.contains("AccountNotFound");
                last_error = Some(anyhow::anyhow!(e));
                if !is_not_found {
                    break;
                }
            }
        }
        if attempt + 1 < POOL_FETCH_RETRIES {
            sleep(Duration::from_millis(POOL_FETCH_RETRY_DELAY_MS)).await;
        }
    }
    Err(last_error.expect("retry loop must record last error"))
}

/// Burn any remaining dust tokens and close the ATA to recover rent.
/// Returns (success, Option<tx_signature>).

pub(super) async fn check_remaining_token_balance(
    rpc_client: &RpcClient,
    wallet: &Pubkey,
    mint: &Pubkey,
    token_program: &Pubkey,
) -> u64 {
    // Derive ATA address
    let ata_program = Pubkey::from_str_const("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
    let (ata, _) = Pubkey::find_program_address(
        &[wallet.as_ref(), token_program.as_ref(), mint.as_ref()],
        &ata_program,
    );
    match rpc_client
        .get_token_account_balance_with_commitment(&ata, CommitmentConfig::confirmed())
        .await
    {
        Ok(resp) => resp.value.amount.parse::<u64>().unwrap_or(0),
        Err(_) => 0,
    }
}
