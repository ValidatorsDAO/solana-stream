//! The details of a watched mint.

use crate::{
    shreds_udp::watch::{filter_pump_details, merge_mint_detail},
    txn::MintDetail,
};
use solana_pubkey::Pubkey;

fn make_detail(
    mint: Pubkey,
    action: Option<&'static str>,
    label: Option<&'static str>,
    sol_amount: Option<u64>,
) -> MintDetail {
    MintDetail {
        mint,
        label,
        action,
        sol_amount,
        token_amount: None,
        name: None,
        symbol: None,
        uri: None,
    }
}

#[test]
fn merge_keeps_create_and_backfills_buy_amounts() {
    let mint = Pubkey::new_from_array([1u8; 32]);
    let mut current = make_detail(mint, Some("create"), Some("pump:create"), None);
    let incoming = MintDetail {
        token_amount: Some(42),
        ..make_detail(mint, Some("buy"), Some("pump:buy"), Some(200))
    };

    merge_mint_detail(&mut current, &incoming);

    assert_eq!(current.action, Some("create"));
    assert_eq!(current.label, Some("pump:create"));
    assert_eq!(current.sol_amount, Some(200));
    assert_eq!(current.token_amount, Some(42));
}

#[test]
fn filter_drops_trade_and_small_buys() {
    let mint_buy_small = Pubkey::new_from_array([2u8; 32]);
    let mint_buy_large = Pubkey::new_from_array([3u8; 32]);
    let mint_create = Pubkey::new_from_array([4u8; 32]);
    let mint_trade = Pubkey::new_from_array([5u8; 32]);

    let mut details = vec![
        make_detail(mint_buy_small, Some("buy"), Some("pump:buy"), Some(50)),
        make_detail(mint_buy_large, Some("buy"), Some("pump:buy"), Some(200)),
        make_detail(mint_create, Some("create"), Some("pump:create"), None),
        make_detail(mint_trade, Some("trade"), Some("pump:trade"), None),
    ];

    filter_pump_details(&mut details, 100);

    assert!(details
        .iter()
        .all(|d| matches!(d.action, Some("buy") | Some("sell") | Some("create"))));
    assert!(details.iter().any(|d| d.mint == mint_create));
    assert!(details.iter().any(|d| d.mint == mint_buy_large));
    assert!(!details.iter().any(|d| d.mint == mint_buy_small));
    assert!(!details.iter().any(|d| d.mint == mint_trade));
}
