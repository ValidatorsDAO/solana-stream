//! The Geyser updates of a slot.

use std::{sync::LazyLock, time::SystemTime};

use solana_message::VersionedMessage;
use solana_stream_sdk::{
    decode_entries,
    yellowstone_grpc_proto::prelude::{subscribe_update::UpdateOneof, *},
    VersionedTransaction,
};

/// The transactions of the sample input.
pub static SAMPLE: LazyLock<Vec<VersionedTransaction>> = LazyLock::new(|| {
    let mut input = &include_bytes!("../../inputs/sample.entries")[..];
    let mut transactions = Vec::new();

    // Each message has its length in front, see bench/README.md.
    while let Some((length, rest)) = input.split_first_chunk() {
        let (message, rest) = rest.split_at(u32::from_le_bytes(*length) as usize);

        for entry in decode_entries(message).unwrap() {
            transactions.extend(entry.transactions);
        }
        input = rest;
    }
    transactions
});

/// The same, as a Geyser server writes them.
static UPDATES: LazyLock<Vec<Transaction>> =
    LazyLock::new(|| SAMPLE.iter().map(transaction).collect());

fn transaction(from: &VersionedTransaction) -> Transaction {
    let message = &from.message;
    let header = message.header();
    let config = match message {
        VersionedMessage::V1(message) => Some(TransactionConfig {
            priority_fee: message.config.priority_fee,
            compute_unit_limit: message.config.compute_unit_limit,
            loaded_accounts_data_size_limit: message.config.loaded_accounts_data_size_limit,
            heap_size: message.config.heap_size,
        }),
        _ => None,
    };
    let instructions = message.instructions().iter();
    let lookups = message.address_table_lookups().unwrap_or_default().iter();
    Transaction {
        signatures: from.signatures.iter().map(|s| s.as_ref().into()).collect(),
        message: Some(Message {
            header: Some(MessageHeader {
                num_required_signatures: header.num_required_signatures.into(),
                num_readonly_signed_accounts: header.num_readonly_signed_accounts.into(),
                num_readonly_unsigned_accounts: header.num_readonly_unsigned_accounts.into(),
            }),
            account_keys: (message.static_account_keys().iter())
                .map(|key| key.as_ref().into())
                .collect(),
            recent_blockhash: message.recent_blockhash().as_ref().into(),
            instructions: instructions
                .map(|instruction| CompiledInstruction {
                    program_id_index: instruction.program_id_index.into(),
                    accounts: instruction.accounts.clone(),
                    data: instruction.data.clone(),
                })
                .collect(),
            versioned: !matches!(message, VersionedMessage::Legacy(_)),
            address_table_lookups: lookups
                .map(|lookup| MessageAddressTableLookup {
                    account_key: lookup.account_key.as_ref().into(),
                    writable_indexes: lookup.writable_indexes.clone(),
                    readonly_indexes: lookup.readonly_indexes.clone(),
                })
                .collect(),
            config,
        }),
    }
}

/// How many transactions a slot has.
pub const TRANSACTIONS: u8 = 3;

/// What a slot has for a request: its transactions, an account, the block meta and the slot
/// itself, each for the filters that ask for it. The bank of a slot has the number of the slot.
/// A slot that is cut short has the first transaction only.
pub fn of_slot(request: &SubscribeRequest, slot: u64, cut_short: bool) -> Vec<SubscribeUpdate> {
    let mut updates = Vec::new();
    let mut push = |filters: Vec<String>, update: &dyn Fn() -> UpdateOneof| {
        if !filters.is_empty() {
            updates.push(SubscribeUpdate {
                filters,
                created_at: Some(SystemTime::now().into()),
                update_oneof: Some(update()),
            });
        }
    };

    for index in 0..if cut_short { 1 } else { TRANSACTIONS } {
        push(request.transactions.keys().cloned().collect(), &|| {
            let number = slot as usize * usize::from(TRANSACTIONS) + usize::from(index);
            let mut transaction = UPDATES[number % UPDATES.len()].clone();
            let signature = &mut transaction.signatures[0];
            signature[..8].copy_from_slice(&slot.to_le_bytes());
            signature[8] = index;
            UpdateOneof::Transaction(SubscribeUpdateTransaction {
                transaction: Some(SubscribeUpdateTransactionInfo {
                    signature: signature.clone(),
                    transaction: Some(transaction),
                    index: index.into(),
                    ..Default::default()
                }),
                slot,
                bank_id: slot,
            })
        });
    }

    if cut_short {
        return updates;
    }
    push(request.accounts.keys().cloned().collect(), &|| {
        UpdateOneof::Account(SubscribeUpdateAccount {
            account: Some(SubscribeUpdateAccountInfo {
                pubkey: vec![1; 32],
                lamports: slot,
                write_version: slot,
                ..Default::default()
            }),
            slot,
            is_startup: false,
            bank_id: Some(slot),
        })
    });
    push(request.blocks_meta.keys().cloned().collect(), &|| {
        UpdateOneof::BlockMeta(SubscribeUpdateBlockMeta {
            slot,
            parent_slot: slot - 1,
            bank_id: slot,
            ..Default::default()
        })
    });

    for status in [SlotStatus::SlotProcessed, SlotStatus::SlotConfirmed] {
        push(request.slots.keys().cloned().collect(), &|| {
            UpdateOneof::Slot(SubscribeUpdateSlot {
                slot,
                parent: Some(slot - 1),
                status: status as i32,
                dead_error: None,
                bank_id: Some(slot),
            })
        });
    }
    updates
}
