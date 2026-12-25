//! Finding watched programs in transactions.

use crate::txn::{detect_program_hit, MintDetail, ProgramHit, ProgramWatchConfig};
use log::info;
use solana_pubkey::Pubkey;
use solana_transaction::versioned::VersionedTransaction;
use std::collections::BTreeMap;

#[derive(Debug)]
pub struct WatchEvent {
    pub slot: u64,
    pub hit: ProgramHit,
    pub details: Vec<MintDetail>,
}

pub(super) fn detail_action_priority(action: Option<&str>) -> u8 {
    match action {
        Some("buy") | Some("sell") => 2,
        Some("create") => 1,
        _ => 0,
    }
}

pub(super) fn merge_mint_detail(current: &mut MintDetail, incoming: &MintDetail) {
    let current_priority = detail_action_priority(current.action);
    let incoming_priority = detail_action_priority(incoming.action);
    let current_is_create = matches!(current.action, Some("create"));
    let incoming_is_trade = matches!(incoming.action, Some("buy") | Some("sell"));
    let incoming_is_create = matches!(incoming.action, Some("create"));

    if incoming_is_create {
        // Prefer create over later trade classification; keep existing amounts.
        current.action = Some("create");
        if let Some(label) = incoming.label {
            current.label = Some(label);
        }
        // Keep amounts/names if already present; otherwise let the generic merge below fill them.
        if current.sol_amount.is_none() {
            current.sol_amount = incoming.sol_amount;
        }
        if current.token_amount.is_none() {
            current.token_amount = incoming.token_amount;
        }
        if current.name.is_none() {
            current.name = incoming.name.clone();
        }
        if current.symbol.is_none() {
            current.symbol = incoming.symbol.clone();
        }
        if current.uri.is_none() {
            current.uri = incoming.uri.clone();
        }
        return;
    } else if current_is_create && incoming_is_trade {
        // Keep create, but backfill amounts from the trade.
        if current.sol_amount.is_none() {
            current.sol_amount = incoming.sol_amount;
        }
        if current.token_amount.is_none() {
            current.token_amount = incoming.token_amount;
        }
        return;
    } else {
        if let Some(action) = incoming.action {
            if incoming_priority > current_priority || current.action.is_none() {
                current.action = Some(action);
            }
        }
        if let Some(label) = incoming.label {
            if current.label.is_none() || incoming_priority > current_priority {
                current.label = Some(label);
            }
        }
        if let Some(sol) = incoming.sol_amount {
            if current.sol_amount.is_none() || incoming_priority >= current_priority {
                current.sol_amount = Some(sol);
            }
        }
        if let Some(token) = incoming.token_amount {
            if current.token_amount.is_none() || incoming_priority >= current_priority {
                current.token_amount = Some(token);
            }
        }
    }

    if current.name.is_none() {
        current.name = incoming.name.clone();
    }
    if current.symbol.is_none() {
        current.symbol = incoming.symbol.clone();
    }
    if current.uri.is_none() {
        current.uri = incoming.uri.clone();
    }
}

pub(super) fn filter_pump_details(details: &mut Vec<MintDetail>, pump_min_lamports: u64) {
    details.retain(|d| matches!(d.action, Some("buy") | Some("sell") | Some("create")));
    if pump_min_lamports == 0 {
        return;
    }
    details.retain(|d| match d.action {
        Some("buy") | Some("sell") => d
            .sol_amount
            .map(|amt| amt >= pump_min_lamports)
            .unwrap_or(false),
        // If create already carries the initial buy amounts (create/buy), apply the threshold too.
        Some("create") => d
            .sol_amount
            .map(|amt| amt >= pump_min_lamports)
            .unwrap_or(true),
        _ => false,
    });
}

pub fn collect_watch_events(
    slot: u64,
    txs: &[&VersionedTransaction],
    watch_cfg: &ProgramWatchConfig,
    pump_min_lamports: u64,
) -> Vec<WatchEvent> {
    let _ = pump_min_lamports;
    let mut events = Vec::new();
    for tx in txs {
        if let Some(hit) = detect_program_hit(tx, watch_cfg) {
            let mut detail_map: BTreeMap<Pubkey, MintDetail> = hit
                .mints
                .iter()
                .map(|m| {
                    let action = match m.label {
                        Some("pump:create") => Some("create"),
                        Some("pump:buy") => Some("buy"),
                        Some("pump:buy_exact") => Some("buy"),
                        Some("pump:sell") => Some("sell"),
                        Some("pump:trade") => Some("trade"),
                        _ => None,
                    };
                    (
                        m.mint,
                        MintDetail {
                            mint: m.mint,
                            label: m.label,
                            action,
                            token_amount: None,
                            sol_amount: None,
                            name: None,
                            symbol: None,
                            uri: None,
                        },
                    )
                })
                .collect();
            for d in &watch_cfg.detailers {
                for det in d.detail(tx, watch_cfg, &hit.mints) {
                    detail_map
                        .entry(det.mint)
                        .and_modify(|curr| merge_mint_detail(curr, &det))
                        .or_insert(det);
                }
            }
            if detail_map.is_empty() {
                continue;
            }
            let mut details: Vec<MintDetail> = detail_map.values().cloned().collect();
            details.sort_by_key(|a| a.mint);
            details.dedup_by(|a, b| a.mint == b.mint);
            events.push(WatchEvent { slot, hit, details });
        }
    }
    events
}

pub fn log_watch_events(
    slot: u64,
    txs: &[&VersionedTransaction],
    watch_cfg: &ProgramWatchConfig,
    log_watch_hits: bool,
    pump_min_lamports: u64,
) {
    if !log_watch_hits {
        return;
    }
    fn mint_priority(detail: &MintDetail) -> u8 {
        if let Some(action) = detail.action {
            if action == "create" {
                return 0;
            }
            if action == "trade" {
                return 1;
            }
        }
        if let Some(label) = detail.label {
            if label.starts_with("pump:") {
                return 2;
            }
        }
        10
    }

    for event in collect_watch_events(slot, txs, watch_cfg, pump_min_lamports) {
        let prefix = match (event.hit.program_hit, event.hit.authority_hit) {
            (true, true) => "🎯🐣",
            (true, false) => "🎯",
            (false, true) => "🐣",
            _ => "👀",
        };
        let mut details = event.details;
        filter_pump_details(&mut details, pump_min_lamports);
        details.sort_by(|a, b| {
            mint_priority(a)
                .cmp(&mint_priority(b))
                .then_with(|| a.mint.cmp(&b.mint))
        });
        details.dedup_by(|a, b| a.mint == b.mint);
        if details.is_empty() {
            continue;
        }
        if let Some(primary) = details.first() {
            let is_create =
                primary.action == Some("create") || primary.label == Some("pump:create");
            let base_kind = primary.action.or(primary.label).unwrap_or("unknown");
            let kind =
                if is_create && (primary.sol_amount.is_some() || primary.token_amount.is_some()) {
                    "create/buy"
                } else if is_create {
                    "create"
                } else {
                    base_kind
                };
            let missing_amounts = primary.sol_amount.is_none() && primary.token_amount.is_none();
            // Pump.fun instruction data includes SOL limits (max for buy/create, min for sell).
            // Exact-SOL buys use the precise input amount.
            enum SolLimit {
                Max,
                Min,
            }
            let is_pump = primary
                .label
                .map(|l| l.starts_with("pump:"))
                .unwrap_or(false);
            let is_buy_exact = primary.label == Some("pump:buy_exact");
            let sol_limit = if is_pump && primary.sol_amount.is_some() {
                match primary.action {
                    Some("buy") if !is_buy_exact => Some(SolLimit::Max),
                    Some("create") => Some(SolLimit::Max),
                    Some("sell") => Some(SolLimit::Min),
                    _ => None,
                }
            } else {
                None
            };
            let icon = if missing_amounts {
                "❓"
            } else if is_create {
                "🐣"
            } else {
                match primary.action {
                    Some("buy") => "🟢",
                    Some("sell") => "🔻",
                    _ => "🪙",
                }
            };
            let lamports_display = primary
                .sol_amount
                .map(|l| match sol_limit {
                    Some(SolLimit::Max) => format!("{} (max)", l),
                    Some(SolLimit::Min) => format!("{} (min)", l),
                    None => l.to_string(),
                })
                .unwrap_or_else(|| "-".to_string());
            let sol_display = primary
                .sol_amount
                .map(|lamports| {
                    let base = format!("{:.9}", lamports as f64 / 1_000_000_000_f64);
                    match sol_limit {
                        Some(SolLimit::Max) => format!("{} (max)", base),
                        Some(SolLimit::Min) => format!("{} (min)", base),
                        None => base,
                    }
                })
                .unwrap_or_else(|| "-".to_string());
            let token_amount_display = primary
                .token_amount
                .map(|t| t.to_string())
                .unwrap_or_else(|| "-".to_string());
            info!(
                "{} {}\n  slot: {}\n  sig: {}\n  mint: {}\n  kind: {}\n  lamports: {}\n  sol: {}\n  token_amount: {}",
                icon,
                prefix,
                slot,
                event.hit.signature,
                primary.mint,
                kind,
                lamports_display,
                sol_display,
                token_amount_display
            );
        } else {
            let mint = event
                .hit
                .mints
                .first()
                .map(|m| m.mint.to_string())
                .unwrap_or_else(|| "<unknown>".to_string());
            info!(
                "❓ {}\n  slot: {}\n  sig: {}\n  mint: {}\n  kind: unknown\n  lamports: -\n  sol: -\n  token_amount: -",
                prefix, slot, event.hit.signature, mint
            );
        }
    }
}
