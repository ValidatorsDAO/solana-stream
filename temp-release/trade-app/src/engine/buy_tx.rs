use super::buy_outcome::{submit_and_confirm_buy, BuySubmitCtx};
use super::rpc::push_error_log;
use crate::state::AppState;
use log::info;
use solana_instruction::{AccountMeta, Instruction};
use solana_rpc_client::nonblocking::rpc_client::RpcClient;
use solana_sdk::pubkey::Pubkey;
use solana_sdk::signer::{keypair::Keypair, Signer};
use solana_sdk::transaction::Transaction;
use std::sync::Arc;
use tokio::sync::RwLock;
use ultima_swap_pumpfun::{self as pumpswap, Pool};

pub(super) struct BuyPlan {
    pub(super) pool_address: Pubkey,
    pub(super) base_mint: Pubkey,
    pub(super) pool_data: Pool,
    pub(super) keypair: Keypair,
    pub(super) buy_amount_lamports: u64,
    pub(super) base_amount_out: u64,
    pub(super) max_quote_in: u64,
    pub(super) slippage_bps: u64,
    pub(super) sell_multiplier: f64,
    pub(super) fee_idx: usize,
    pub(super) webhook_url: Option<String>,
    pub(super) state: Arc<RwLock<AppState>>,
    pub(super) rpc_client: Arc<RpcClient>,
    pub(super) send_rpc_client: Arc<RpcClient>,
}

pub(super) async fn execute_buy_tx(plan: BuyPlan) {
    let BuyPlan {
        pool_address,
        base_mint,
        pool_data,
        keypair,
        buy_amount_lamports,
        base_amount_out,
        max_quote_in,
        slippage_bps,
        sell_multiplier,
        fee_idx,
        webhook_url,
        state,
        rpc_client,
        send_rpc_client,
    } = plan;

    // Determine graduated token's token program (SPL Token or Token-2022).
    // PumpSwap calls graduated token "quote_mint"; we call it "base_mint" in engine.
    let quote_token_program = match rpc_client.get_account(&base_mint).await {
        Ok(acct) => acct.owner,
        Err(e) => {
            push_error_log(
                &state, pool_address, base_mint, buy_amount_lamports,
                format!("Failed to fetch mint account for token program detection: {:?}", e),
            ).await;
            return;
        }
    };
    info!(
        "Graduated token {} uses token program {}",
        base_mint, quote_token_program
    );

    info!(
        "Buying {} base atoms for max {} lamports on pool {}",
        base_amount_out, max_quote_in, pool_address
    );

    // 1) Create graduated token ATA (PumpSwap's quote_mint)
    let mut instructions = vec![pumpswap::create_ata_if_needed(
        &keypair.pubkey(),
        &base_mint,
        &quote_token_program,
    )];

    // 2) Create WSOL ATA + wrap SOL for the buy
    let wsol_mint = pumpswap::WSOL_MINT;
    let wsol_ata = Pubkey::find_program_address(
        &[
            keypair.pubkey().as_ref(),
            pumpswap::TOKEN_PROGRAM.as_ref(),
            wsol_mint.as_ref(),
        ],
        &pumpswap::ASSOCIATED_TOKEN_PROGRAM,
    ).0;
    // CreateIdempotent for WSOL ATA
    instructions.push(pumpswap::create_ata_if_needed(
        &keypair.pubkey(),
        &wsol_mint,
        &pumpswap::TOKEN_PROGRAM,
    ));
    // Transfer SOL to WSOL ATA (SystemProgram.Transfer = instruction index 2, 12-byte data)
    {
        let transfer_data = {
            let mut d = vec![2, 0, 0, 0]; // instruction index 2 = Transfer (little-endian u32)
            d.extend_from_slice(&max_quote_in.to_le_bytes());
            d
        };
        instructions.push(Instruction {
            program_id: pumpswap::SYSTEM_PROGRAM,
            accounts: vec![
                AccountMeta::new(keypair.pubkey(), true),  // from
                AccountMeta::new(wsol_ata, false),         // to
            ],
            data: transfer_data,
        });
    }
    // SyncNative to update WSOL balance
    instructions.push(Instruction {
        program_id: pumpswap::TOKEN_PROGRAM,
        accounts: vec![AccountMeta::new(wsol_ata, false)],
        data: vec![17], // SyncNative instruction discriminator
    });

    // PumpSwap naming: "sell" = spend base(WSOL), receive quote(graduated)
    // This is what we want when "buying" the graduated token.
    let sell_ix = match pumpswap::build_sell(pumpswap::SellParams {
        pool: pool_address,
        pool_data,
        user: keypair.pubkey(),
        base_amount_in: buy_amount_lamports,
        // min graduated tokens (with slippage)
        min_quote_amount_out: pumpswap::with_slippage_min(base_amount_out, slippage_bps)
            .unwrap_or(0),
        fee_recipient_index: fee_idx,
        quote_token_program,
    }) {
        Ok(ix) => ix,
        Err(e) => {
            push_error_log(
                &state,
                pool_address,
                base_mint,
                buy_amount_lamports,
                format!("Build sell(buy graduated) ix failed: {:?}", e),
            )
            .await;
            return;
        }
    };
    instructions.push(sell_ix);

    // Close WSOL ATA after buy to reclaim rent + leftover SOL
    instructions.push(Instruction {
        program_id: pumpswap::TOKEN_PROGRAM,
        accounts: vec![
            AccountMeta::new(wsol_ata, false),                          // account to close
            AccountMeta::new(keypair.pubkey(), false),                  // destination
            AccountMeta::new_readonly(keypair.pubkey(), true),          // authority
        ],
        data: vec![9], // CloseAccount instruction discriminator
    });

    let recent_blockhash = match rpc_client.get_latest_blockhash().await {
        Ok(bh) => bh,
        Err(e) => {
            push_error_log(
                &state,
                pool_address,
                base_mint,
                buy_amount_lamports,
                format!("Blockhash failed: {:?}", e),
            )
            .await;
            return;
        }
    };

    let tx = Transaction::new_signed_with_payer(
        &instructions,
        Some(&keypair.pubkey()),
        &[&keypair],
        recent_blockhash,
    );

    // Skip preflight simulation — the pool exists at confirmed level but
    // preflight runs at finalized, causing AccountNotInitialized (0xbc4).
    submit_and_confirm_buy(BuySubmitCtx {
        pool_address,
        base_mint,
        wallet_pubkey: keypair.pubkey(),
        quote_token_program,
        buy_amount_lamports,
        base_amount_out,
        sell_multiplier,
        webhook_url,
        tx,
        state,
        rpc_client,
        send_rpc_client,
    })
    .await;
}
