//! Finding the mints of a transaction, and what it does with them.

use super::{MintDetail, MintDetailer, MintFinder, MintInfo, ProgramWatchConfig};
use solana_pubkey::Pubkey;
use solana_transaction::versioned::VersionedTransaction;
use std::{collections::BTreeMap, sync::Arc};

const PUMPFUN_CREATE_DISC: [u8; 8] = [0x18, 0x1e, 0xc8, 0x28, 0x05, 0x1c, 0x07, 0x77];
const PUMPFUN_CREATE_V2_DISC: [u8; 8] = [0xd6, 0x90, 0x4c, 0xec, 0x5f, 0x8b, 0x31, 0xb4];
const PUMPFUN_BUY_DISC: [u8; 8] = [0x66, 0x06, 0x3d, 0x12, 0x01, 0xda, 0xeb, 0xea];
const PUMPFUN_BUY_EXACT_SOL_IN_DISC: [u8; 8] = [0x38, 0xfc, 0x74, 0x08, 0x9e, 0xdf, 0xcd, 0x5f];
const PUMPFUN_SELL_DISC: [u8; 8] = [0x33, 0xe6, 0x85, 0xa4, 0x01, 0x7f, 0x83, 0xad];

fn insert_mint(map: &mut BTreeMap<Pubkey, MintInfo>, mint: Pubkey, label: Option<&'static str>) {
    map.entry(mint)
        .and_modify(|info| {
            if info.label.is_none() && label.is_some() {
                info.label = label;
            }
        })
        .or_insert(MintInfo { mint, label });
}

/// Default SPL Token/Token-2022 finder: looks for Initialize/MintTo tags at accounts[0].
pub struct SplTokenMintFinder;

impl MintFinder for SplTokenMintFinder {
    fn find_mints(&self, tx: &VersionedTransaction, cfg: &ProgramWatchConfig) -> Vec<MintInfo> {
        let mut mint_accounts = BTreeMap::new();
        let keys = tx.message.static_account_keys();
        for ix in tx.message.instructions() {
            let Some(program_id) = keys.get(ix.program_id_index as usize) else {
                continue;
            };
            if !cfg.token_program_ids.iter().any(|id| id == program_id) {
                continue;
            }
            let Some(tag) = ix.data.first() else {
                continue;
            };
            if matches!(tag, 0 | 7 | 14 | 20) {
                if let Some(mint_idx) = ix.accounts.first() {
                    if let Some(mint) = keys.get(*mint_idx as usize) {
                        insert_mint(&mut mint_accounts, *mint, Some("spl-token"));
                    }
                }
            }
        }
        mint_accounts.into_values().collect()
    }
}

/// Pump.fun finder: picks mint from pump.fun instructions by account position (create_v2/buy/sell).
pub struct PumpfunAccountMintFinder {
    pumpfun_ids: Vec<Pubkey>,
}

impl PumpfunAccountMintFinder {
    pub fn new(pumpfun_ids: Vec<Pubkey>) -> Self {
        Self { pumpfun_ids }
    }
}

pub(super) fn is_system_id(pk: &Pubkey) -> bool {
    solana_sdk_ids::system_program::check_id(pk)
}

impl MintFinder for PumpfunAccountMintFinder {
    fn find_mints(&self, tx: &VersionedTransaction, _cfg: &ProgramWatchConfig) -> Vec<MintInfo> {
        let keys = tx.message.static_account_keys();
        let mut mints = BTreeMap::new();
        for ix in tx.message.instructions() {
            let Some(program_id) = keys.get(ix.program_id_index as usize) else {
                continue;
            };
            if !self.pumpfun_ids.iter().any(|id| id == program_id) {
                continue;
            }
            let kind = match ix.data.get(0..8) {
                Some(bytes) if bytes == PUMPFUN_CREATE_V2_DISC || bytes == PUMPFUN_CREATE_DISC => {
                    Some("pump:create")
                }
                Some(bytes) if bytes == PUMPFUN_BUY_DISC => Some("pump:buy"),
                Some(bytes) if bytes == PUMPFUN_BUY_EXACT_SOL_IN_DISC => Some("pump:buy_exact"),
                Some(bytes) if bytes == PUMPFUN_SELL_DISC => Some("pump:sell"),
                _ => None,
            };

            match kind {
                Some("pump:create") => {
                    if let Some(mint_idx) = ix.accounts.first() {
                        if let Some(mint) = keys.get(*mint_idx as usize) {
                            if !is_system_id(mint) {
                                insert_mint(&mut mints, *mint, Some("pump:create"));
                            }
                        }
                    }
                }
                Some("pump:buy") | Some("pump:buy_exact") | Some("pump:sell") => {
                    if ix.accounts.len() > 2 {
                        if let Some(mint_idx) = ix.accounts.get(2) {
                            if let Some(mint) = keys.get(*mint_idx as usize) {
                                if !is_system_id(mint) {
                                    insert_mint(&mut mints, *mint, kind);
                                }
                            }
                        }
                    }
                }
                _ => {
                    // Fallback: keep a generic trade tag if we can't classify (e.g., new ix name)
                    if ix.accounts.len() > 2 {
                        if let Some(mint_idx) = ix.accounts.get(2) {
                            if let Some(mint) = keys.get(*mint_idx as usize) {
                                if !is_system_id(mint) {
                                    insert_mint(&mut mints, *mint, Some("pump:trade"));
                                }
                            }
                        }
                    }
                }
            }
        }
        mints.into_values().collect()
    }
}

/// Pump.fun detailer: adds action metadata based on label.
pub struct PumpfunDetailer {
    pumpfun_ids: Vec<Pubkey>,
}

impl PumpfunDetailer {
    pub fn new(pumpfun_ids: Vec<Pubkey>) -> Self {
        Self { pumpfun_ids }
    }
}

impl MintDetailer for PumpfunDetailer {
    fn detail(
        &self,
        tx: &VersionedTransaction,
        _cfg: &ProgramWatchConfig,
        mints: &[MintInfo],
    ) -> Vec<MintDetail> {
        let keys = tx.message.static_account_keys();
        let mut out = BTreeMap::new();
        for ix in tx.message.instructions() {
            let Some(program_id) = keys.get(ix.program_id_index as usize) else {
                continue;
            };
            if !self.pumpfun_ids.iter().any(|id| id == program_id) {
                continue;
            }
            let disc = ix.data.get(0..8);
            let kind = match disc {
                Some(bytes) if bytes == PUMPFUN_CREATE_V2_DISC || bytes == PUMPFUN_CREATE_DISC => {
                    Some("create")
                }
                Some(bytes) if bytes == PUMPFUN_BUY_DISC => Some("buy"),
                Some(bytes) if bytes == PUMPFUN_BUY_EXACT_SOL_IN_DISC => Some("buy_exact"),
                Some(bytes) if bytes == PUMPFUN_SELL_DISC => Some("sell"),
                _ => None,
            };
            let mint_idx = match kind {
                Some("create") => ix.accounts.first(),
                _ => ix.accounts.get(2),
            };
            let Some(mint_idx) = mint_idx else {
                continue;
            };
            let Some(mint) = keys.get(*mint_idx as usize) else {
                continue;
            };
            if is_system_id(mint) {
                continue;
            }
            if kind.is_none() {
                // Unknown discriminator: skip to avoid bogus values.
                continue;
            }
            let (token_amount, sol_amount) = match kind {
                Some("create") => (None, None),
                Some("buy_exact") => (
                    None,
                    ix.data
                        .get(8..16)
                        .and_then(|b| b.try_into().ok())
                        .map(u64::from_le_bytes),
                ),
                _ => (
                    ix.data
                        .get(8..16)
                        .and_then(|b| b.try_into().ok())
                        .map(u64::from_le_bytes),
                    ix.data
                        .get(16..24)
                        .and_then(|b| b.try_into().ok())
                        .map(u64::from_le_bytes),
                ),
            };
            let (action, label) = match kind {
                Some("create") => (Some("create"), Some("pump:create")),
                Some("buy") => (Some("buy"), Some("pump:buy")),
                Some("buy_exact") => (Some("buy"), Some("pump:buy_exact")),
                Some("sell") => (Some("sell"), Some("pump:sell")),
                _ => (None, None),
            };
            let entry = out.entry(*mint).or_insert(MintDetail {
                mint: *mint,
                label,
                action,
                sol_amount,
                token_amount,
                name: None,
                symbol: None,
                uri: None,
            });
            if let Some(k) = action {
                if entry.action.is_none() || entry.action == Some("create") {
                    entry.action = Some(k);
                    entry.label = label;
                }
            }
            if sol_amount.is_some() {
                entry.sol_amount = sol_amount;
            }
            if token_amount.is_some() {
                entry.token_amount = token_amount;
            }
        }
        for m in mints {
            out.entry(m.mint).or_insert_with(|| {
                let action = m.label.map(|l| {
                    let trimmed = l.trim_start_matches("pump:");
                    match trimmed {
                        "trade" => "sell",
                        "buy_exact" => "buy",
                        other => other,
                    }
                });
                MintDetail {
                    mint: m.mint,
                    label: m.label,
                    action,
                    sol_amount: None,
                    token_amount: None,
                    name: None,
                    symbol: None,
                    uri: None,
                }
            });
        }
        out.into_values().collect()
    }
}

/// Composite finder: aggregates multiple strategies.
pub struct CompositeMintFinder {
    finders: Vec<Arc<dyn MintFinder + Send + Sync>>,
}

impl CompositeMintFinder {
    pub fn new(finders: Vec<Arc<dyn MintFinder + Send + Sync>>) -> Self {
        Self { finders }
    }
}

impl MintFinder for CompositeMintFinder {
    fn find_mints(&self, tx: &VersionedTransaction, cfg: &ProgramWatchConfig) -> Vec<MintInfo> {
        let mut out = BTreeMap::new();
        for f in &self.finders {
            for m in f.find_mints(tx, cfg) {
                insert_mint(&mut out, m.mint, m.label);
            }
        }
        out.into_values().collect()
    }
}
