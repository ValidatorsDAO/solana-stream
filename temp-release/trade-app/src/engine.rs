use crate::i18n;
use crate::state::{AppState, PositionStatus};
use crate::webhook::notify_discord;
use log::info;
use std::sync::Arc;
use tokio::sync::RwLock;
use ultima_swap_pumpfun::{accounts::POOL_DISCRIMINATOR, Pool};

mod buy;
mod buy_outcome;
mod buy_tx;
mod cleanup;
mod restore;
mod rpc;
mod sell;
mod sell_outcome;
mod sell_tx;
#[cfg(test)]
mod tests;

pub use buy::handle_new_pool;
pub use restore::restore_positions_from_wallet;
pub use sell::check_and_sell_positions;

pub(super) const FEE_RECIPIENT_COUNT: usize = 8;
pub(super) const TX_FEE_RESERVE: u64 = 10_000_000; // 0.01 SOL
pub(super) const POOL_FETCH_RETRIES: usize = 10;
pub(super) const POOL_FETCH_RETRY_DELAY_MS: u64 = 80;

pub fn deserialize_pool_lenient(data: &[u8]) -> Result<Pool, std::io::Error> {
    if data.len() < 8 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Account data too short",
        ));
    }
    if data[..8] != POOL_DISCRIMINATOR {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Invalid Pool discriminator",
        ));
    }
    solana_sdk::borsh1::try_from_slice_unchecked::<Pool>(&data[8..]).map_err(|e| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string())
    })
}

async fn mark_position_status(state: &Arc<RwLock<AppState>>, id: &str, status: PositionStatus) {
    let mut s = state.write().await;
    if let Some(p) = s.positions.get_mut(id) {
        p.status = status;
    }
}

/// In single-shot mode (`config.auto_loop == false`), set `running = false`
/// once a buy/sell cycle has fully wound down (no active or selling positions).
/// Has no effect when `auto_loop` is true or when the bot was already stopped.
async fn maybe_auto_stop_after_cycle(state: &Arc<RwLock<AppState>>) {
    let msg = i18n::auto_loop_disabled_stopped();
    let webhook_url = {
        let mut s = state.write().await;
        if !s.running || s.config.auto_loop {
            return;
        }
        if s.active_position_count() != 0 {
            return;
        }
        s.running = false;
        s.push_notification(
            solana_sdk::pubkey::Pubkey::default(),
            solana_sdk::pubkey::Pubkey::default(),
            msg.clone(),
        );
        info!("AUTO_LOOP=false → trading stopped after one buy/sell cycle");
        s.webhook_url.clone()
    };
    if let Some(url) = webhook_url {
        tokio::spawn(async move { notify_discord(&url, &msg).await });
    }
}
