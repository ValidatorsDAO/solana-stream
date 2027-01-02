use super::*;
use crate::state::{AppState, Position, PositionStatus};
use chrono::Utc;
use solana_sdk::pubkey::Pubkey;
use std::sync::Arc;
use tokio::sync::RwLock;

fn make_state(auto_loop: bool, running: bool) -> Arc<RwLock<AppState>> {
    let mut s = AppState::new(None);
    s.config.auto_loop = auto_loop;
    s.running = running;
    Arc::new(RwLock::new(s))
}

fn insert_active_position(s: &mut AppState) {
    let id = "test-pos".to_string();
    s.positions.insert(
        id.clone(),
        Position {
            id,
            pool: Pubkey::new_unique(),
            base_mint: Pubkey::new_unique(),
            buy_price_lamports: 100_000,
            base_amount: 1,
            bought_at: Utc::now(),
            status: PositionStatus::Active,
            total_sell_lamports: 0,
            quote_token_program: Pubkey::default(),
        },
    );
}

#[tokio::test]
async fn stops_when_auto_loop_off_and_no_positions() {
    let state = make_state(false, true);
    maybe_auto_stop_after_cycle(&state).await;
    assert!(!state.read().await.running, "should auto-stop");
}

#[tokio::test]
async fn keeps_running_when_auto_loop_on() {
    let state = make_state(true, true);
    maybe_auto_stop_after_cycle(&state).await;
    assert!(state.read().await.running, "auto_loop=true must keep running");
}

#[tokio::test]
async fn keeps_running_when_active_position_remains() {
    let state = make_state(false, true);
    {
        let mut s = state.write().await;
        insert_active_position(&mut s);
    }
    maybe_auto_stop_after_cycle(&state).await;
    assert!(
        state.read().await.running,
        "must wait for all positions to close"
    );
}

#[tokio::test]
async fn noop_when_already_stopped() {
    let state = make_state(false, false);
    maybe_auto_stop_after_cycle(&state).await;
    assert!(!state.read().await.running);
}

#[tokio::test]
async fn an_error_in_the_trade_log_has_no_credentials_of_a_url() {
    let state = make_state(false, true);
    let error = "Blockhash failed: request for https://edge.erpc.global/?api-key=SECRET";
    rpc::push_error_log(&state, Pubkey::default(), Pubkey::default(), 0, error.into()).await;
    let state = state.read().await;
    assert_eq!(
        state.trade_logs[0].error.as_deref(),
        Some("Blockhash failed: request for https://edge.erpc.global/…")
    );
}
