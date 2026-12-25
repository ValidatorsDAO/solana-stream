use std::str::FromStr;
use std::{collections::BTreeSet, sync::Arc};

use solana_message::VersionedMessage;
use solana_pubkey::Pubkey;
use solana_sdk_ids::vote::id as vote_program_id;
use solana_signature::Signature;
use solana_transaction::versioned::VersionedTransaction;

mod mints;
pub use mints::{
    CompositeMintFinder, PumpfunAccountMintFinder, PumpfunDetailer, SplTokenMintFinder,
};

const TOKEN_PROGRAM_ID: &str = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
const TOKEN_2022_PROGRAM_ID: &str = "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb";
const DEFAULT_PUMPFUN_PROGRAM_ID: &str = "6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P";
#[derive(Clone)]
pub struct ProgramWatchConfig {
    pub program_ids: Vec<Pubkey>,
    pub authorities: Vec<Pubkey>,
    pub token_program_ids: Vec<Pubkey>,
    pub skip_vote_txs: bool,
    pub mint_finder: Arc<dyn MintFinder + Send + Sync>,
    pub detailers: Vec<Arc<dyn MintDetailer + Send + Sync>>,
}

impl ProgramWatchConfig {
    pub fn new(program_ids: Vec<Pubkey>, authorities: Vec<Pubkey>) -> Self {
        let mf = Arc::new(default_mint_finder(&program_ids));
        Self {
            program_ids: program_ids.clone(),
            authorities,
            token_program_ids: default_token_program_ids(),
            skip_vote_txs: true,
            mint_finder: mf.clone(),
            detailers: default_detailers_from_programs(&program_ids),
        }
    }

    pub fn with_token_program_ids(mut self, token_program_ids: Vec<Pubkey>) -> Self {
        self.token_program_ids = token_program_ids;
        self
    }

    pub fn with_skip_vote_txs(mut self, skip_vote_txs: bool) -> Self {
        self.skip_vote_txs = skip_vote_txs;
        self
    }

    pub fn with_mint_finder(mut self, mint_finder: Arc<dyn MintFinder + Send + Sync>) -> Self {
        self.mint_finder = mint_finder;
        self
    }

    pub fn with_detailers(mut self, detailers: Vec<Arc<dyn MintDetailer + Send + Sync>>) -> Self {
        self.detailers = detailers;
        self
    }
}

#[derive(Debug, Clone)]
pub struct ProgramHit {
    pub signature: Signature,
    pub program_hit: bool,
    pub authority_hit: bool,
    pub mints: Vec<MintInfo>,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct MintInfo {
    pub mint: Pubkey,
    pub label: Option<&'static str>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MintDetail {
    pub mint: Pubkey,
    pub label: Option<&'static str>,
    pub action: Option<&'static str>,
    pub sol_amount: Option<u64>,
    pub token_amount: Option<u64>,
    pub name: Option<String>,
    pub symbol: Option<String>,
    pub uri: Option<String>,
}

pub fn parse_pubkeys_env(var: &str, defaults: &[&str]) -> Vec<Pubkey> {
    let raw = std::env::var(var).ok();
    parse_pubkeys(raw.as_deref(), defaults)
}

pub fn parse_pubkeys(raw: Option<&str>, defaults: &[&str]) -> Vec<Pubkey> {
    let mut set = BTreeSet::new();

    match raw {
        Some(value) => {
            for part in value.split(',') {
                let trimmed = part.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(pk) = Pubkey::from_str(trimmed) {
                    set.insert(pk);
                }
            }
        }
        None => {
            for def in defaults {
                if let Ok(pk) = Pubkey::from_str(def) {
                    set.insert(pk);
                }
            }
        }
    }

    set.into_iter().collect()
}

pub fn default_token_program_ids() -> Vec<Pubkey> {
    parse_pubkeys(None, &[TOKEN_PROGRAM_ID, TOKEN_2022_PROGRAM_ID])
}

pub fn is_vote_transaction(tx: &VersionedTransaction) -> bool {
    let keys = tx.message.static_account_keys();
    tx.message.instructions().iter().any(|ix| {
        keys.get(ix.program_id_index as usize)
            .map(|pid| pid == &vote_program_id())
            .unwrap_or(false)
    })
}

pub fn detect_program_hit(
    tx: &VersionedTransaction,
    cfg: &ProgramWatchConfig,
) -> Option<ProgramHit> {
    if cfg.program_ids.is_empty() && cfg.authorities.is_empty() {
        return None;
    }
    let keys = tx.message.static_account_keys();
    let authority_hit = !cfg.authorities.is_empty()
        && keys
            .iter()
            .any(|key| cfg.authorities.iter().any(|auth| auth == key));
    let mut program_hit = false;

    for ix in tx.message.instructions() {
        let Some(program_id) = keys.get(ix.program_id_index as usize) else {
            continue;
        };
        if cfg.skip_vote_txs && *program_id == vote_program_id() {
            return None;
        }
        if !program_hit && cfg.program_ids.iter().any(|want| want == program_id) {
            program_hit = true;
        }
    }

    let mint_accounts: Vec<MintInfo> = cfg.mint_finder.find_mints(tx, cfg);
    if !program_hit && !authority_hit {
        return None;
    }

    Some(ProgramHit {
        signature: tx.signatures.first().cloned().unwrap_or_default(),
        program_hit,
        authority_hit,
        mints: mint_accounts,
    })
}

pub fn extract_mint_accounts(
    message: &VersionedMessage,
    token_program_ids: &[Pubkey],
) -> Vec<Pubkey> {
    let mut mints = BTreeSet::new();
    let keys = message.static_account_keys();
    for ix in message.instructions() {
        let Some(program_id) = keys.get(ix.program_id_index as usize) else {
            continue;
        };
        if !token_program_ids.iter().any(|id| id == program_id) {
            continue;
        }
        let Some(tag) = ix.data.first() else {
            continue;
        };
        // Token program: 0 InitializeMint, 7 MintTo, 14 MintToChecked, 20 InitializeMint2
        if matches!(tag, 0 | 7 | 14 | 20) {
            if let Some(mint_idx) = ix.accounts.first() {
                if let Some(mint) = keys.get(*mint_idx as usize) {
                    mints.insert(*mint);
                }
            }
        }
    }
    mints.into_iter().collect()
}

pub fn first_signatures<'a, I>(txs: I, limit: usize, skip_vote_txs: bool) -> Vec<Signature>
where
    I: IntoIterator<Item = &'a VersionedTransaction>,
{
    txs.into_iter()
        .filter(|tx| !(skip_vote_txs && is_vote_transaction(tx)))
        .filter_map(|tx| tx.signatures.first())
        .take(limit)
        .cloned()
        .collect()
}

pub fn fmt_pubkeys(pubkeys: &[Pubkey]) -> Vec<String> {
    pubkeys.iter().map(|p| p.to_string()).collect()
}

pub trait MintFinder {
    fn find_mints(&self, tx: &VersionedTransaction, cfg: &ProgramWatchConfig) -> Vec<MintInfo>;
}

pub trait MintDetailer {
    fn detail(
        &self,
        tx: &VersionedTransaction,
        cfg: &ProgramWatchConfig,
        mints: &[MintInfo],
    ) -> Vec<MintDetail>;
}

fn default_mint_finder(program_ids: &[Pubkey]) -> CompositeMintFinder {
    let mut pumpfun_ids: Vec<Pubkey> = program_ids.to_vec();
    if pumpfun_ids.is_empty() {
        if let Ok(id) = Pubkey::from_str(DEFAULT_PUMPFUN_PROGRAM_ID) {
            pumpfun_ids.push(id);
        }
    }
    CompositeMintFinder::new(vec![
        Arc::new(PumpfunAccountMintFinder::new(pumpfun_ids.clone())),
        Arc::new(SplTokenMintFinder),
    ])
}

pub fn default_detailers_from_programs(
    program_ids: &[Pubkey],
) -> Vec<Arc<dyn MintDetailer + Send + Sync>> {
    let mut pumpfun_ids: Vec<Pubkey> = program_ids.to_vec();
    if pumpfun_ids.is_empty() {
        if let Ok(id) = Pubkey::from_str(DEFAULT_PUMPFUN_PROGRAM_ID) {
            pumpfun_ids.push(id);
        }
    }
    vec![Arc::new(PumpfunDetailer::new(pumpfun_ids))]
}

#[cfg(test)]
mod tests {
    use super::{mints::is_system_id, *};
    use solana_message::{compiled_instruction::CompiledInstruction, Message};

    #[test]
    fn watches_the_token_2022_program_and_skips_system_mints() {
        let program = Pubkey::from_str_const("TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb");
        let mint = Pubkey::new_from_array([7; 32]);
        let config = ProgramWatchConfig::new(vec![], vec![mint]);
        let tx = VersionedTransaction {
            signatures: vec![],
            message: VersionedMessage::Legacy(Message {
                account_keys: vec![mint, program],
                instructions: vec![CompiledInstruction {
                    program_id_index: 1,
                    accounts: vec![0],
                    data: vec![20],
                }],
                ..Message::default()
            }),
        };
        let hit = detect_program_hit(&tx, &config).unwrap();
        assert_eq!(
            hit.mints,
            vec![MintInfo {
                mint,
                label: Some("spl-token")
            }]
        );
        assert!(is_system_id(&solana_sdk_ids::system_program::id()));
        assert!(!is_system_id(&mint));
    }
}
