//! Failure-mode, invalid-page, and account-verification discovery tests.

use super::sources::indexed_candidates;
use super::tests::{fixture, page, serve};
use super::{verify, Candidate};
use serde_json::{json, Value};
use solana_account_decoder::{encode_ui_account, UiAccountEncoding};
use solana_rpc_client::nonblocking::rpc_client::RpcClient;
use solana_sdk::pubkey::Pubkey;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use ultima_swap_pumpfun::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WSOL_MINT};

#[tokio::test]
async fn coordinator_aborts_failed_scans_and_reserve_reads_without_installing_monitors() {
    use crate::{engine::restore_positions_from_wallet, state::AppState};
    use solana_sdk::signer::{keypair::Keypair, Signer};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::RwLock;

    let mut state = AppState::new(None);
    let wallet = Keypair::new();
    let owner = wallet.pubkey();
    state.wallet = Some(wallet);
    let state = Arc::new(RwLock::new(state));
    let send_attempts = Arc::new(AtomicUsize::new(0));
    let attempts = send_attempts.clone();
    let send_rpc = Arc::new(RpcClient::new(
        serve(move |_| {
            attempts.fetch_add(1, Ordering::SeqCst);
            Value::Null
        })
        .await,
    ));
    let (pair, token, pool) = fixture(owner, Pubkey::new_unique(), TOKEN_PROGRAM, 12);
    let index = serve(move |_| page(owner, &[pair], 45, Value::Null)).await;
    let token = encode_ui_account(
        &pair.token_account,
        &token,
        UiAccountEncoding::Base64,
        None,
        None,
    );
    let pool = encode_ui_account(&pair.pool, &pool, UiAccountEncoding::Base64, None, None);
    let url = serve(move |req| {
        let result = match req["method"].as_str().unwrap() {
            "getSlot" => json!(40),
            "getGenesisHash" => json!(Pubkey::default().to_string()),
            "getMultipleAccounts" => json!({"context":{"slot":46},"value":[token,pool]}),
            "getTokenAccountsByOwner" | "getTokenAccountBalance" => {
                return json!({"jsonrpc":"2.0","id":req["id"],"error":{"code":-32001,"message":"fixture unavailable"}});
            }
            method => panic!("unexpected coordinator call {method}"),
        };
        json!({"jsonrpc":"2.0","id":req["id"],"result":result})
    }).await;
    let rpc = Arc::new(RpcClient::new(url));

    for (adapter, expected) in [
        (None, "Wallet account scan failed"),
        (Some(index.as_str()), "reserve balance"),
    ] {
        let err =
            restore_positions_from_wallet(state.clone(), rpc.clone(), send_rpc.clone(), adapter)
                .await
                .unwrap_err();

        assert!(err.to_string().contains(expected), "{err:#}");

        assert!(state.read().await.positions.is_empty());

        assert!(state.read().await.trade_logs.is_empty());
    }

    let empty = serve(move |_| page(owner, &[], 45, Value::Null)).await;
    restore_positions_from_wallet(state.clone(), rpc, send_rpc, Some(&empty))
        .await
        .unwrap();

    assert!(state.read().await.positions.is_empty());

    assert_eq!(send_attempts.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn invalid_index_pages_abort_even_after_a_good_first_page() {
    let owner = Pubkey::new_unique();
    let a = Candidate {
        token_account: Pubkey::new_unique(),
        pool: Pubkey::new_unique(),
    };
    let b = Candidate {
        pool: Pubkey::new_unique(),
        ..a
    };
    let valid = page(owner, &[a], 42, json!("more"));
    let mut missing_cursor = page(owner, &[], 42, Value::Null);
    missing_cursor.as_object_mut().unwrap().remove("nextCursor");
    let mut wrong_chain = page(owner, &[], 42, Value::Null);
    wrong_chain["genesisHash"] = json!(Pubkey::new_unique().to_string());

    for pages in [
        vec![page(owner, &[], 39, Value::Null)],
        vec![valid.clone(), page(owner, &[], 43, Value::Null)],
        vec![valid.clone(), page(owner, &[b], 42, Value::Null)],
        vec![valid.clone(), valid.clone()],
        vec![valid.clone(), missing_cursor],
        vec![page(Pubkey::new_unique(), &[], 42, Value::Null)],
        vec![wrong_chain],
    ] {
        let pages = Mutex::new(VecDeque::from(pages));
        let url = serve(move |_| pages.lock().unwrap().pop_front().unwrap()).await;

        assert!(
            indexed_candidates(&url, owner, &Pubkey::default().to_string(), 40)
                .await
                .is_err()
        );
    }

    let empty = serve(move |_| page(owner, &[], 42, Value::Null)).await;

    assert!(
        indexed_candidates(&empty, owner, &Pubkey::default().to_string(), 40)
            .await
            .unwrap()
            .1
            .is_empty()
    );

    // Valid but unserved URL; unavailable discovery must not produce an empty restore.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let unavailable = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);

    assert!(
        indexed_candidates(&unavailable, owner, &Pubkey::default().to_string(), 40)
            .await
            .is_err()
    );
}

#[test]
fn verify_checks_both_account_owners_ata_mints_discriminator_and_frozen_state() {
    let owner = Pubkey::new_unique();
    let mint = Pubkey::new_unique();
    let (pair, token, pool) = fixture(owner, mint, TOKEN_2022_PROGRAM, 17);

    assert_eq!(
        verify(owner, pair, &token, &pool).unwrap().unwrap().amount,
        17
    );

    assert!(verify(Pubkey::new_unique(), pair, &token, &pool).is_err());
    let wrong_ata = Candidate {
        token_account: Pubkey::new_unique(),
        ..pair
    };

    assert!(verify(owner, wrong_ata, &token, &pool).is_err());
    let mut invalid = token.clone();
    invalid.data[108] = 2;

    assert!(verify(owner, pair, &invalid, &pool).is_err());
    invalid.owner = Pubkey::new_unique();

    assert!(verify(owner, pair, &invalid, &pool).is_err());
    let mut invalid = pool.clone();
    invalid.data[..8].fill(0);

    assert!(verify(owner, pair, &token, &invalid).is_err());
    invalid = pool.clone();
    invalid.owner = Pubkey::new_unique();

    assert!(verify(owner, pair, &token, &invalid).is_err());
    invalid = pool;
    invalid.data[43..75].copy_from_slice(mint.as_ref());
    invalid.data[75..107].copy_from_slice(WSOL_MINT.as_ref());

    assert!(verify(owner, pair, &token, &invalid).is_err());
}
