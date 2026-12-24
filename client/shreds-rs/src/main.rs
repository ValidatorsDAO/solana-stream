use blocktime::prepare_log_message;
use chrono::{DateTime, Utc};
use solana_stream_sdk::{CommitmentLevel, ShredstreamClient};
use std::collections::HashMap;
use std::env;
use std::sync::Arc;
use stream::{run_shreds_stream, IDLE_TIMEOUT};
use tokio::sync::Mutex;

mod blocktime;
mod stream;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    dotenvy::dotenv().ok();
    env_logger::init();
    let endpoint = env::var("SHREDS_ENDPOINT")
        .unwrap_or_else(|_| "http://shreds-ams6-1.erpc.global".to_string());

    // The filter is experimental
    let request = ShredstreamClient::create_entries_request_for_accounts(
        vec![],
        vec![],
        vec![],
        Some(CommitmentLevel::Processed),
    );

    let transactions_by_slot = Arc::new(Mutex::new(
        HashMap::<u64, Vec<(String, DateTime<Utc>)>>::new(),
    ));
    let block_time_cache = blocktime::BlockTimeCache::new(
        &env::var("SOLANA_RPC_ENDPOINT")
            .unwrap_or("https://api.mainnet-beta.solana.com".to_string()),
    );

    let latency_handle = {
        let block_time_cache = block_time_cache.clone();
        let transactions_by_slot = transactions_by_slot.clone();
        tokio::spawn(async move {
            blocktime::latency_monitor_task(block_time_cache, transactions_by_slot).await;
        })
    };

    let stream_handle = tokio::spawn(async move {
        run_shreds_stream(&endpoint, request, IDLE_TIMEOUT, |data| {
            let transactions_by_slot = transactions_by_slot.clone();
            async move {
                prepare_log_message(data.slot, &transactions_by_slot).await;

                // You can see data with deserializing like below
                // let entries = match solana_stream_sdk::decode_entries(&data.entries) {
                //     Ok(e) => e,
                //     Err(e) => {
                //         println!("Deserialization failed with err: {e}");
                //         return;
                //     }
                // };
                // println!(
                //     "slot {}, entries: {}, transactions: {}",
                //     data.slot,
                //     entries.len(),
                //     entries.iter().map(|e| e.transactions.len()).sum::<usize>()
                // );
            }
        })
        .await;
    });

    tokio::try_join!(latency_handle, stream_handle)?;

    Ok(())
}
