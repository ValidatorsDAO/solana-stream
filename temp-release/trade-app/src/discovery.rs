//! Read-only startup discovery. Only the operator's adapter or the v4 compatibility
//! path enumerates accounts. The regular read RPC supplies the balances and pool data.
use crate::engine::deserialize_pool_lenient;
use anyhow::{anyhow, bail, ensure, Context, Result};
use serde::Deserialize;
use serde_json::json;
use serde_with::{serde_as, DisplayFromStr};
use solana_account::Account;
use solana_account_decoder::{UiAccountData, UiAccountEncoding, UiDataSliceConfig};
use solana_commitment_config::CommitmentConfig;
use solana_rpc_client::nonblocking::rpc_client::RpcClient;
use solana_rpc_client_api::{
    config::{RpcAccountInfoConfig, RpcProgramAccountsConfig},
    filter::{Memcmp, RpcFilterType},
    request::{RpcRequest, TokenAccountsFilter},
    response::{Response, RpcKeyedAccount},
};
use solana_sdk::pubkey::Pubkey;
use spl_token_2022_interface::{
    extension::StateWithExtensions,
    state::{Account as TokenAccount, AccountState},
};
use std::{
    collections::{BTreeMap, HashSet},
    time::Duration,
};
use ultima_swap_pumpfun::accounts::POOL_DISCRIMINATOR;
use ultima_swap_pumpfun::{
    ASSOCIATED_TOKEN_PROGRAM, PUMP_AMM_PROGRAM_ID, TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WSOL_MINT,
};

// getMultipleAccounts accepts at most 100 keys. Keep each token account and its
// pool in the same response context.
const PAIRS_PER_READ: usize = 50;
const MAX_PAGES: usize = 128;
const MAX_PAIRS: usize = 4096;
const MAX_PAGE_BYTES: usize = 128 * 1024;

#[serde_as]
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Candidate {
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
struct Page {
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

fn read_config(slot: u64) -> RpcAccountInfoConfig {
    RpcAccountInfoConfig {
        encoding: Some(UiAccountEncoding::Base64),
        commitment: Some(CommitmentConfig::finalized()),
        min_context_slot: Some(slot),
        ..Default::default()
    }
}

fn wallet_ata(owner: &Pubkey, mint: &Pubkey, program: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(
        &[owner.as_ref(), program.as_ref(), mint.as_ref()],
        &ASSOCIATED_TOKEN_PROGRAM,
    )
    .0
}

fn verify(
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

async fn indexed_candidates(
    url: &str,
    owner: Pubkey,
    genesis: &str,
    floor: u64,
) -> Result<(u64, Vec<Candidate>)> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut cursor: Option<String> = None;
    let mut seen = HashSet::new();
    let mut snapshot = None;
    let mut pairs = BTreeMap::new();
    for _ in 0..MAX_PAGES {
        let mut response = client
            .post(url)
            .json(&json!({
                "owner": owner.to_string(), "genesisHash": genesis, "commitment": "finalized",
                "minContextSlot": floor, "cursor": cursor,
            }))
            .send()
            .await
            .map_err(reqwest::Error::without_url)
            .context("Position index request failed")?;
        ensure!(
            response.status().is_success(),
            "Position index returned HTTP {}",
            response.status().as_u16()
        );
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(reqwest::Error::without_url)?
        {
            ensure!(
                chunk.len() <= MAX_PAGE_BYTES - bytes.len(),
                "Position index page exceeds limit"
            );
            bytes.extend_from_slice(&chunk);
        }
        let page: Page = serde_json::from_slice(&bytes).context("Invalid position index page")?;
        ensure!(
            page.owner == owner && page.genesis_hash == genesis,
            "Position index wallet or cluster mismatch"
        );
        ensure!(
            page.context_slot >= floor
                && *snapshot.get_or_insert(page.context_slot) == page.context_slot,
            "Stale or inconsistent position index snapshot"
        );
        for pair in page.positions {
            if let Some(previous) = pairs.insert(pair.token_account, pair) {
                ensure!(
                    previous == pair,
                    "Position index returned conflicting pools for one token account"
                );
            }
        }
        ensure!(
            pairs.len() <= MAX_PAIRS,
            "Position index exceeds account limit"
        );
        match page.next_cursor {
            serde_json::Value::Null => {
                return Ok((page.context_slot, pairs.into_values().collect()))
            }
            serde_json::Value::String(next) if !next.is_empty() && seen.insert(next.clone()) => {
                cursor = Some(next)
            }
            _ => bail!("Invalid or repeated position index cursor"),
        }
    }
    bail!("Position index exceeds page limit")
}

// Migration path for existing v4.x operators. Use the same point-read validation
// after discovery; an unavailable scan never becomes an empty wallet.
async fn legacy_candidates(
    rpc: &RpcClient,
    owner: Pubkey,
    floor: u64,
) -> Result<(u64, Vec<Candidate>)> {
    let mut latest = floor;
    let mut pairs = BTreeMap::new();
    for program in [TOKEN_PROGRAM, TOKEN_2022_PROGRAM] {
        let result = rpc
            .get_token_accounts_by_owner_with_commitment(
                &owner,
                TokenAccountsFilter::ProgramId(program),
                CommitmentConfig::finalized(),
            )
            .await
            .map_err(|_| {
                anyhow!("Wallet account scan failed; configure POSITION_DISCOVERY_URL on Agave v5")
            })?;
        ensure!(result.context.slot >= floor, "Stale wallet scan");
        latest = latest.max(result.context.slot);
        for keyed in result.value {
            let UiAccountData::Json(parsed) = keyed.account.data else {
                bail!("Invalid wallet scan data")
            };
            let info = &parsed.parsed["info"];
            let mint: Pubkey = info["mint"].as_str().context("Missing mint")?.parse()?;
            let amount: u64 = info["tokenAmount"]["amount"]
                .as_str()
                .context("Missing token amount")?
                .parse()?;
            if mint == WSOL_MINT || amount == 0 {
                continue;
            }
            let token_account: Pubkey = keyed.pubkey.parse()?;
            if token_account != wallet_ata(&owner, &mint, &program) {
                log::warn!("Ignoring non-associated token account {token_account}; the sell builder spends the wallet ATA");
                continue;
            }
            let filters = [
                (0, POOL_DISCRIMINATOR.as_slice()),
                (43, WSOL_MINT.as_ref()),
                (75, mint.as_ref()),
            ]
            .map(|(offset, bytes)| {
                RpcFilterType::Memcmp(Memcmp::new_raw_bytes(offset, bytes.to_vec()))
            });
            let config = RpcProgramAccountsConfig {
                filters: Some(filters.to_vec()),
                account_config: RpcAccountInfoConfig {
                    data_slice: Some(UiDataSliceConfig {
                        offset: 0,
                        length: 0,
                    }),
                    ..read_config(result.context.slot)
                },
                with_context: Some(true),
                ..Default::default()
            };
            let pools: Response<Vec<RpcKeyedAccount>> = rpc
                .send(
                    RpcRequest::GetProgramAccounts,
                    json!([PUMP_AMM_PROGRAM_ID.to_string(), config]),
                )
                .await
                .map_err(|_| {
                    anyhow!(
                        "Pool scan for {mint} failed; configure POSITION_DISCOVERY_URL on Agave v5"
                    )
                })?;
            ensure!(pools.context.slot >= result.context.slot, "Stale pool scan");
            latest = latest.max(pools.context.slot);
            let mut selected: Option<Pubkey> = None;
            for account in pools.value {
                let key: Pubkey = account.pubkey.parse()?;
                selected = Some(selected.map_or(key, |previous| previous.min(key)));
            }
            if let Some(pool) = selected {
                pairs.insert(
                    token_account,
                    Candidate {
                        token_account,
                        pool,
                    },
                );
            } else {
                log::info!("No supported WSOL-base PumpSwap pool for {mint}");
            }
        }
    }
    Ok((latest, pairs.into_values().collect()))
}

#[cfg(test)]
mod tests;
