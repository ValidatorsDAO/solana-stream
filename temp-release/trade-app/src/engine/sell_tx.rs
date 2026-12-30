use super::sell_outcome::{submit_and_confirm_sell, SellSubmitCtx};
use super::mark_position_status;
use crate::state::{AppState, Position, PositionStatus};
use log::error;
use solana_instruction::{AccountMeta, Instruction};
use solana_rpc_client::nonblocking::rpc_client::RpcClient;
use solana_sdk::pubkey::Pubkey;
use solana_sdk::signer::{keypair::Keypair, Signer};
use solana_sdk::transaction::Transaction;
use std::sync::Arc;
use tokio::sync::RwLock;
use ultima_swap_pumpfun::{self as pumpswap, Pool};

pub(super) struct SellPlan {
    pub(super) id: String,
    pub(super) position: Position,
    pub(super) pool_address: Pubkey,
    pub(super) pool_data: Pool,
    pub(super) keypair: Keypair,
    pub(super) min_quote_out: u64,
    pub(super) fee_idx: usize,
    pub(super) state: Arc<RwLock<AppState>>,
    pub(super) rpc_client: Arc<RpcClient>,
    pub(super) send_rpc_client: Arc<RpcClient>,
}

pub(super) async fn execute_sell_tx(plan: SellPlan) {
    let SellPlan {
        id,
        position,
        pool_address,
        pool_data,
        keypair,
        min_quote_out,
        fee_idx,
        state,
        rpc_client,
        send_rpc_client,
    } = plan;
        // PumpSwap "Buy" = buy base(WSOL) by spending quote(graduated tokens)
        // This is what we want: sell graduated tokens → receive SOL.
        let sell_ix = match pumpswap::build_buy(pumpswap::BuyParams {
            pool: pool_address,
            pool_data,
            user: keypair.pubkey(),
            base_amount_out: min_quote_out,            // min WSOL (lamports) to receive
            max_quote_amount_in: position.base_amount, // graduated tokens to spend
            fee_recipient_index: fee_idx,
            quote_token_program: position.quote_token_program,
        }) {
            Ok(ix) => ix,
            Err(e) => {
                error!("Build sell ix failed: {:?}", e);
                mark_position_status(&state, &id, PositionStatus::Failed).await;
                return;
            }
        };

        let bh = match rpc_client.get_latest_blockhash().await {
            Ok(bh) => bh,
            Err(e) => {
                error!("Blockhash for sell failed: {:?}", e);
                mark_position_status(&state, &id, PositionStatus::Failed).await;
                return;
            }
        };

        // Build WSOL ATA CreateIdempotent instruction (needed to receive SOL from swap)
        let wsol_mint = Pubkey::from_str_const("So11111111111111111111111111111111111111112");
        let token_program = Pubkey::from_str_const("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
        let ata_program = Pubkey::from_str_const("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
        let system_program = Pubkey::from_str_const("11111111111111111111111111111111");
        let (wsol_ata, _) = Pubkey::find_program_address(
            &[keypair.pubkey().as_ref(), token_program.as_ref(), wsol_mint.as_ref()],
            &ata_program,
        );
        // CreateIdempotent (discriminator = 1)
        let create_wsol_ata_ix = Instruction {
            program_id: ata_program,
            accounts: vec![
                AccountMeta::new(keypair.pubkey(), true),   // funding
                AccountMeta::new(wsol_ata, false),          // ata
                AccountMeta::new_readonly(keypair.pubkey(), false), // wallet
                AccountMeta::new_readonly(wsol_mint, false),       // mint
                AccountMeta::new_readonly(system_program, false),
                AccountMeta::new_readonly(token_program, false),
            ],
            data: vec![1], // CreateIdempotent
        };

        // Close WSOL ATA after swap to recover SOL
        let close_wsol_ix = Instruction {
            program_id: token_program,
            accounts: vec![
                AccountMeta::new(wsol_ata, false),
                AccountMeta::new(keypair.pubkey(), false),
                AccountMeta::new_readonly(keypair.pubkey(), true),
            ],
            data: vec![9], // CloseAccount
        };

        let tx = Transaction::new_signed_with_payer(
            &[create_wsol_ata_ix, sell_ix, close_wsol_ix],
            Some(&keypair.pubkey()),
            &[&keypair],
            bh,
        );

        submit_and_confirm_sell(SellSubmitCtx {
            id,
            position,
            keypair,
            min_quote_out,
            tx,
            state,
            rpc_client,
            send_rpc_client,
        })
        .await;
}
