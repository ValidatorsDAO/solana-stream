//! Indexed and legacy RPC discovery sources for wallet position restore.

use super::{
    read_config, wallet_ata, Candidate, Page, MAX_PAGES, MAX_PAGE_BYTES, MAX_PAIRS,
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use serde_json::json;
use solana_account_decoder::{UiAccountData, UiDataSliceConfig};
use solana_commitment_config::CommitmentConfig;
use solana_rpc_client::nonblocking::rpc_client::RpcClient;
use solana_rpc_client_api::{
    config::{RpcAccountInfoConfig, RpcProgramAccountsConfig},
    filter::{Memcmp, RpcFilterType},
    request::{RpcRequest, TokenAccountsFilter},
    response::{Response, RpcKeyedAccount},
};
use solana_sdk::pubkey::Pubkey;
use std::collections::{BTreeMap, HashSet};
use std::time::Duration;
use ultima_swap_pumpfun::{
    accounts::POOL_DISCRIMINATOR, PUMP_AMM_PROGRAM_ID, TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WSOL_MINT,
};

pub(super) async fn indexed_candidates(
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
pub(super) async fn legacy_candidates(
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
                log::warn!(
                    "Ignoring non-associated token account {token_account}; \
                     the sell builder spends the wallet ATA"
                );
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

