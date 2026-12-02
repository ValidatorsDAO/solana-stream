use super::*;
use axum::{routing::post, Json, Router};
use serde_json::Value;
use solana_account_decoder::encode_ui_account;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

// Local fixtures serve only the read calls the test expects.
async fn serve(respond: impl Fn(Value) -> Value + Send + Sync + 'static) -> String {
    let respond = Arc::new(respond);
    let app = Router::new().route(
        "/",
        post(move |Json(body): Json<Value>| {
            let respond = respond.clone();
            async move { Json(respond(body)) }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

fn fixture(
    owner: Pubkey,
    mint: Pubkey,
    program: Pubkey,
    amount: u64,
) -> (Candidate, Account, Account) {
    let pair = Candidate {
        token_account: wallet_ata(&owner, &mint, &program),
        pool: Pubkey::new_unique(),
    };
    // Initialized SPL Token base layout, also valid for Token-2022. Append its
    // account-type byte and an ImmutableOwner TLV to cover extended ATAs.
    let mut token = Account {
        owner: program,
        data: vec![0; 165],
        ..Default::default()
    };
    token.data[..32].copy_from_slice(mint.as_ref());
    token.data[32..64].copy_from_slice(owner.as_ref());
    token.data[64..72].copy_from_slice(&amount.to_le_bytes());
    token.data[108] = 1;
    if program == TOKEN_2022_PROGRAM {
        token.data.extend_from_slice(&[2, 7, 0, 0, 0]);
    }
    // PumpSwap appends fields over time. Keep trailing bytes in this fixture.
    let mut pool = Account {
        owner: PUMP_AMM_PROGRAM_ID,
        data: vec![0; 260],
        ..Default::default()
    };
    pool.data[..8].copy_from_slice(&POOL_DISCRIMINATOR);
    pool.data[43..75].copy_from_slice(WSOL_MINT.as_ref());
    pool.data[75..107].copy_from_slice(mint.as_ref());
    (pair, token, pool)
}

fn page(owner: Pubkey, pairs: &[Candidate], slot: u64, cursor: Value) -> Value {
    let positions: Vec<_> = pairs
        .iter()
        .map(|p| json!({"tokenAccount": p.token_account.to_string(), "pool": p.pool.to_string()}))
        .collect();
    json!({"owner":owner.to_string(), "genesisHash":Pubkey::default().to_string(), "contextSlot":slot, "positions":positions, "nextCursor":cursor})
}

#[tokio::test]
async fn restore_survives_restart_and_pages_using_point_reads_only() {
    let owner = Pubkey::new_unique();
    let mut pairs = Vec::new();
    let mut accounts = BTreeMap::new();
    for n in 0..51 {
        let program = if n % 2 == 0 {
            TOKEN_PROGRAM
        } else {
            TOKEN_2022_PROGRAM
        };
        let (pair, token, pool) = fixture(owner, Pubkey::new_unique(), program, n);
        for (key, data) in [(pair.token_account, token), (pair.pool, pool)] {
            accounts.insert(
                key.to_string(),
                encode_ui_account(&key, &data, UiAccountEncoding::Base64, None, None),
            );
        }
        pairs.push(pair);
    }
    let rpc_url = serve(move |req| {
        let result = match req["method"].as_str().unwrap() {
            "getSlot" => {
                assert_eq!(req["params"][0]["commitment"], "finalized");
                json!(40)
            }
            "getGenesisHash" => json!(Pubkey::default().to_string()),
            "getMultipleAccounts" => {
                assert_eq!(req["params"][1]["minContextSlot"], 42);
                assert_eq!(req["params"][1]["commitment"], "finalized");
                let keys = req["params"][0].as_array().unwrap();
                assert!(keys.len() <= 100);
                let values: Vec<_> = keys
                    .iter()
                    .map(|key| &accounts[key.as_str().unwrap()])
                    .collect();
                json!({"context":{"slot":43},"value":values})
            }
            method => panic!("unexpected RPC call {method}"),
        };
        json!({"jsonrpc":"2.0","id":req["id"],"result":result})
    })
    .await;
    let rpc = RpcClient::new(rpc_url);
    let index = serve(move |req| {
        assert_eq!(req["owner"], json!(owner.to_string()));
        assert_eq!(req["genesisHash"], json!(Pubkey::default().to_string()));
        assert_eq!(req["minContextSlot"], 40);
        assert_eq!(req["commitment"], "finalized");
        match req["cursor"].as_str() {
            None => page(owner, &pairs[..25], 42, json!("more")),
            Some("more") => page(owner, &pairs[24..], 42, Value::Null),
            Some(other) => panic!("unexpected cursor {other}"),
        }
    })
    .await;
    let first = discover(&rpc, owner, Some(&index)).await.unwrap();
    assert_eq!(first.len(), 50); // one verified balance is zero
    assert_eq!(
        first.iter().map(|p| p.amount).sum::<u64>(),
        (1..=50).sum::<u64>()
    );
    assert_eq!(first, discover(&rpc, owner, Some(&index)).await.unwrap());
}

#[tokio::test]
async fn legacy_restore_uses_exact_filters_and_latest_scan_slot() {
    let owner = Pubkey::new_unique();
    let mint = Pubkey::new_unique();
    let (pair, token, pool) = fixture(owner, mint, TOKEN_PROGRAM, 77);
    let other_pool = Pubkey::new_unique();
    let selected = pair.pool.min(other_pool);
    let token_ui = encode_ui_account(
        &pair.token_account,
        &token,
        UiAccountEncoding::Base64,
        None,
        None,
    );
    let pool_ui = encode_ui_account(&selected, &pool, UiAccountEncoding::Base64, None, None);
    let url = serve(move |req| {
        let params = &req["params"];
        let result = match req["method"].as_str().unwrap() {
            "getSlot" => json!(40),
            "getTokenAccountsByOwner" => {
                assert_eq!(params[0], json!(owner.to_string()));
                assert_eq!(params[2]["commitment"], "finalized");
                if params[1]["programId"] == json!(TOKEN_2022_PROGRAM.to_string()) {
                    json!({"context":{"slot":43},"value":[]})
                } else {
                    assert_eq!(params[1]["programId"], json!(TOKEN_PROGRAM.to_string()));
                    let mut parsed = json!(token_ui);
                    parsed["data"] = json!({"program":"spl-token","space":165,"parsed":{
                        "type":"account","info":{"owner":owner.to_string(),"mint":mint.to_string(),"tokenAmount":{"amount":"999"}}
                    }});
                    json!({"context":{"slot":42},"value":[{"pubkey":pair.token_account.to_string(),"account":parsed}]})
                }
            }
            "getProgramAccounts" => {
                assert_eq!(params[0], json!(PUMP_AMM_PROGRAM_ID.to_string()));
                assert_eq!(params[1]["withContext"], true);
                assert_eq!(params[1]["dataSlice"], json!({"length":0,"offset":0}));
                assert_eq!(params[1]["minContextSlot"], 42);
                let filters = params[1]["filters"].as_array().unwrap();
                assert_eq!(filters.len(), 3);
                for (filter, (offset, bytes)) in filters.iter().zip([
                    (0, POOL_DISCRIMINATOR.as_slice()), (43, WSOL_MINT.as_ref()), (75, mint.as_ref()),
                ]) {
                    assert_eq!(filter["memcmp"]["offset"], offset);
                    assert_eq!(filter["memcmp"]["bytes"], json!(bytes));
                }
                json!({"context":{"slot":45},"value":[
                    {"pubkey":pair.pool.max(other_pool).to_string(),"account":pool_ui},
                    {"pubkey":selected.to_string(),"account":pool_ui}
                ]})
            }
            "getMultipleAccounts" => {
                assert_eq!(params[0], json!([pair.token_account.to_string(), selected.to_string()]));
                assert_eq!(params[1]["minContextSlot"], 45);
                json!({"context":{"slot":46},"value":[token_ui,pool_ui]})
            }
            method => panic!("unexpected v4 method {method}"),
        };
        json!({"jsonrpc":"2.0","id":req["id"],"result":result})
    }).await;
    let holdings = discover(&RpcClient::new(url), owner, None).await.unwrap();
    assert_eq!(holdings.len(), 1);
    assert_eq!(holdings[0].pool, selected);
    assert_eq!(holdings[0].amount, 77);
}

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
