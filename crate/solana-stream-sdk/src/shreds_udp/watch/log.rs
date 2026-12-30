//! Logging formatting for matched program-watch events.

use super::{collect_watch_events, filter_pump_details};
use crate::txn::{MintDetail, ProgramWatchConfig};
use log::info;
use solana_transaction::versioned::VersionedTransaction;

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
