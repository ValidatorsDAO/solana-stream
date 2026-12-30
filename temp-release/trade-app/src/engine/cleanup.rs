use solana_commitment_config::CommitmentConfig;
use solana_instruction::{AccountMeta, Instruction};
use solana_rpc_client::nonblocking::rpc_client::RpcClient;
use solana_rpc_client_api::config::RpcSendTransactionConfig;
use solana_sdk::pubkey::Pubkey;
use solana_sdk::signer::Signer;
use solana_sdk::transaction::Transaction;
use log::{error, info, warn};
use super::rpc::confirm_transaction;

pub(super) async fn burn_and_close_ata(
    rpc_client: &RpcClient,
    send_rpc_client: &RpcClient,
    keypair: &solana_sdk::signer::keypair::Keypair,
    mint: &Pubkey,
    token_program: &Pubkey,
) -> (bool, Option<String>) {
    let ata_program = Pubkey::from_str_const("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
    let (ata, _) = Pubkey::find_program_address(
        &[keypair.pubkey().as_ref(), token_program.as_ref(), mint.as_ref()],
        &ata_program,
    );

    // Check current balance
    let balance = match rpc_client
        .get_token_account_balance_with_commitment(&ata, CommitmentConfig::confirmed())
        .await
    {
        Ok(resp) => resp.value.amount.parse::<u64>().unwrap_or(0),
        Err(e) => {
            // ATA might not exist (already closed)
            info!("ATA {} not found or error, may already be closed: {:?}", ata, e);
            return (true, None);
        }
    };

    let mut instructions = Vec::new();

    // Burn remaining dust if any
    if balance > 0 {
        // SPL Token Burn instruction (index 8): amount as u64 LE
        let mut burn_data = vec![8];
        burn_data.extend_from_slice(&balance.to_le_bytes());
        instructions.push(Instruction {
            program_id: *token_program,
            accounts: vec![
                AccountMeta::new(ata, false),                          // account
                AccountMeta::new(*mint, false),                        // mint
                AccountMeta::new_readonly(keypair.pubkey(), true),     // authority
            ],
            data: burn_data,
        });
    }

    // CloseAccount instruction (index 9)
    instructions.push(Instruction {
        program_id: *token_program,
        accounts: vec![
            AccountMeta::new(ata, false),                          // account to close
            AccountMeta::new(keypair.pubkey(), false),             // destination for rent
            AccountMeta::new_readonly(keypair.pubkey(), true),     // authority
        ],
        data: vec![9],
    });

    let bh = match rpc_client.get_latest_blockhash().await {
        Ok(bh) => bh,
        Err(e) => {
            error!("Blockhash failed for ATA close: {:?}", e);
            return (false, None);
        }
    };

    let tx = Transaction::new_signed_with_payer(
        &instructions,
        Some(&keypair.pubkey()),
        &[keypair],
        bh,
    );

    let cfg = RpcSendTransactionConfig { skip_preflight: true, ..Default::default() };
    match send_rpc_client.send_transaction_with_config(&tx, cfg).await {
        Ok(sig) => {
            let sig_str = sig.to_string();
            info!("Burn+Close ATA tx sent for {}: sig={}", ata, sig_str);
            match confirm_transaction(rpc_client, &sig, 30).await {
                Ok(true) => {
                    info!("ATA {} closed successfully, rent recovered", ata);
                    (true, Some(sig_str))
                }
                Ok(false) => {
                    warn!("Burn+Close ATA tx failed on-chain: {}", sig_str);
                    (false, Some(sig_str))
                }
                Err(e) => {
                    warn!("Burn+Close ATA tx confirmation timeout: {}", e);
                    (false, Some(sig_str))
                }
            }
        }
        Err(e) => {
            error!("Failed to send burn+close ATA tx for {}: {:?}", ata, e);
            (false, None)
        }
    }
}
