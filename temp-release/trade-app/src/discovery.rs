//! Read-only startup discovery. Only the operator's adapter or the v4 compatibility
//! path enumerates accounts. The regular read RPC supplies the balances and pool data.
use crate::engine::deserialize_pool_lenient;
use anyhow::{anyhow, ensure, Context, Result};
use serde::Deserialize;
use serde_with::{serde_as, DisplayFromStr};
use solana_account::Account;
use solana_account_decoder::UiAccountEncoding;
use solana_commitment_config::CommitmentConfig;
use solana_rpc_client::nonblocking::rpc_client::RpcClient;
use solana_rpc_client_api::{
    config::RpcAccountInfoConfig,
};
use solana_sdk::pubkey::Pubkey;
use spl_token_2022_interface::{
    extension::StateWithExtensions,
    state::{Account as TokenAccount, AccountState},
};
use ultima_swap_pumpfun::{
    ASSOCIATED_TOKEN_PROGRAM, PUMP_AMM_PROGRAM_ID, TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WSOL_MINT,
};

// getMultipleAccounts accepts at most 100 keys. Keep each token account and its
// pool in the same response context.
mod sources;

use sources::{indexed_candidates, legacy_candidates};

pub(super) const PAIRS_PER_READ: usize = 50;
pub(super) const MAX_PAGES: usize = 128;
pub(super) const MAX_PAIRS: usize = 4096;
pub(super) const MAX_PAGE_BYTES: usize = 128 * 1024;

#[serde_as]
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) struct Candidate {
    #[serde_as(as = "DisplayFromStr")]
    token_account: Pubkey,
    #[serde_as(as = "DisplayFromStr")]
    pool: Pubkey,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Holding {
    pub pool: Pubkey,
    pub mint: Pubkey,
    pub amount: u64,
    pub program: Pubkey,
    pub vaults: [Pubkey; 2],
}

#[serde_as]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Page {
    #[serde_as(as = "DisplayFromStr")]
    owner: Pubkey,
    genesis_hash: String,
    context_slot: u64,
    positions: Vec<Candidate>,
    // Require an explicit null at the end. An omitted cursor could truncate a restore.
    next_cursor: serde_json::Value,
}

pub async fn discover(
    rpc: &RpcClient,
    owner: Pubkey,
    adapter: Option<&str>,
) -> Result<Vec<Holding>> {
    let floor = rpc
        .get_slot_with_commitment(CommitmentConfig::finalized())
        .await
        .map_err(|_| anyhow!("Could not get the finalized slot for position restore"))?;
    let (slot, candidates) = match adapter {
        Some(url) => {
            let genesis = rpc
                .get_genesis_hash()
                .await
                .map_err(|_| anyhow!("Could not identify the read RPC cluster"))?;
            indexed_candidates(url, owner, &genesis.to_string(), floor).await?
        }
        None => {
            log::info!(
                "Using v4 account scans for position restore; set POSITION_DISCOVERY_URL for v5"
            );
            legacy_candidates(rpc, owner, floor).await?
        }
    };
    let mut holdings = Vec::new();
    for batch in candidates.chunks(PAIRS_PER_READ) {
        let keys: Vec<_> = batch
            .iter()
            .flat_map(|p| [p.token_account, p.pool])
            .collect();
        let reply = rpc
            .get_multiple_accounts_with_config(&keys, read_config(slot))
            .await
            .map_err(|_| {
                anyhow!("Failed to read candidate account data at finalized slot >= {slot}")
            })?;
        ensure!(
            reply.context.slot >= slot && reply.value.len() == keys.len(),
            "Incomplete or stale candidate account read"
        );
        for (pair, accounts) in batch.iter().zip(reply.value.chunks_exact(2)) {
            let token = accounts[0]
                .as_ref()
                .context("Candidate token account has closed or is unreadable")?;
            let pool = accounts[1]
                .as_ref()
                .context("Candidate pool has closed or is unreadable")?;
            if let Some(holding) = verify(owner, *pair, token, pool)? {
                holdings.push(holding);
            }
        }
    }
    Ok(holdings)
}

pub(super) fn read_config(slot: u64) -> RpcAccountInfoConfig {
    RpcAccountInfoConfig {
        encoding: Some(UiAccountEncoding::Base64),
        commitment: Some(CommitmentConfig::finalized()),
        min_context_slot: Some(slot),
        ..Default::default()
    }
}

pub(super) fn wallet_ata(owner: &Pubkey, mint: &Pubkey, program: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(
        &[owner.as_ref(), program.as_ref(), mint.as_ref()],
        &ASSOCIATED_TOKEN_PROGRAM,
    )
    .0
}

pub(super) fn verify(
    owner: Pubkey,
    pair: Candidate,
    token: &Account,
    pool: &Account,
) -> Result<Option<Holding>> {
    ensure!(
        token.owner == TOKEN_PROGRAM || token.owner == TOKEN_2022_PROGRAM,
        "Unexpected token program"
    );
    let account = StateWithExtensions::<TokenAccount>::unpack(&token.data)
        .context("Invalid token account data")?
        .base;
    ensure!(
        account.owner == owner
            && wallet_ata(&owner, &account.mint, &token.owner) == pair.token_account,
        "Candidate is not the wallet's associated token account"
    );
    ensure!(pool.owner == PUMP_AMM_PROGRAM_ID, "Unexpected pool owner");
    let state = deserialize_pool_lenient(&pool.data).context("Invalid PumpSwap pool")?;
    ensure!(
        state.base_mint == WSOL_MINT
            && state.quote_mint == account.mint
            && account.mint != WSOL_MINT,
        "Pool does not pair WSOL base with the held quote mint"
    );
    if account.amount == 0 {
        return Ok(None);
    }
    ensure!(
        account.state == AccountState::Initialized,
        "Token account is frozen"
    );
    Ok(Some(Holding {
        pool: pair.pool,
        mint: account.mint,
        amount: account.amount,
        program: token.owner,
        vaults: [
            state.pool_base_token_account,
            state.pool_quote_token_account,
        ],
    }))
}


#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_edge;
