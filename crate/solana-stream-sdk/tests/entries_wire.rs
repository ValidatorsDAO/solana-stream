use solana_hash::Hash;
use solana_keypair::Keypair;
use solana_message::{v0, v1, Message, MessageHeader, VersionedMessage};
use solana_signer::Signer;
use solana_stream_sdk::{decode_entries, Entry, VersionedTransaction};

fn mixed_entries() -> Vec<Entry> {
    // A deterministic test-only key; these fixtures never submit transactions.
    let signer = Keypair::new_from_array([7; 32]);
    let header = MessageHeader {
        num_required_signatures: 1,
        num_readonly_signed_accounts: 0,
        num_readonly_unsigned_accounts: 0,
    };
    let messages = [
        VersionedMessage::Legacy(Message::new_with_blockhash(
            &[],
            Some(&signer.pubkey()),
            &Hash::default(),
        )),
        VersionedMessage::V0(v0::Message {
            header,
            account_keys: vec![signer.pubkey()],
            recent_blockhash: Hash::default(),
            instructions: vec![],
            address_table_lookups: vec![],
        }),
        VersionedMessage::V1(v1::Message {
            header,
            config: v1::TransactionConfig {
                priority_fee: Some(12345),
                compute_unit_limit: Some(200_000),
                loaded_accounts_data_size_limit: Some(64_000),
                heap_size: Some(32_768),
            },
            lifetime_specifier: Hash::default(),
            account_keys: vec![signer.pubkey()],
            instructions: vec![],
        }),
    ];
    vec![Entry {
        num_hashes: 1,
        hash: Hash::default(),
        transactions: messages
            .into_iter()
            .map(|message| VersionedTransaction::try_new(message, &[&signer]).unwrap())
            .collect(),
    }]
}

#[test]
fn mixed_legacy_v0_v1_preserves_transactions_and_signatures() {
    let expected = mixed_entries();
    let wire = wincode::serialize(&expected).unwrap();
    let decoded = decode_entries(&wire).unwrap();
    assert_eq!(decoded, expected);
    assert!(matches!(
        decoded[0].transactions[0].message,
        VersionedMessage::Legacy(_)
    ));
    assert!(matches!(
        decoded[0].transactions[1].message,
        VersionedMessage::V0(_)
    ));
    assert!(matches!(
        decoded[0].transactions[2].message,
        VersionedMessage::V1(_)
    ));
    for transaction in &decoded[0].transactions {
        transaction.verify_and_hash_message().unwrap();
    }
    assert_eq!(wincode::serialize(&decoded).unwrap(), wire);
}

#[test]
fn truncated_v1_signature_is_rejected() {
    let mut wire = wincode::serialize(&mixed_entries()).unwrap();
    wire.pop();
    assert!(decode_entries(&wire).is_err());
}

#[test]
fn oversized_vector_length_and_empty_input_are_rejected() {
    assert!(decode_entries(&u64::MAX.to_le_bytes()).is_err());
    assert!(decode_entries(&[]).is_err());
}

#[test]
fn ledger_zero_padding_is_accepted() {
    let expected = mixed_entries();
    let mut wire = wincode::serialize(&expected).unwrap();
    wire.extend_from_slice(&[0; 256]);
    assert_eq!(decode_entries(&wire).unwrap(), expected);
}

// A signed System Program transfer with the program at the last key and an
// authority in the last instruction account. Exercise full-width v1 indexes.
fn account_lock_entries() -> Vec<Entry> {
    use solana_message::compiled_instruction::CompiledInstruction;
    use solana_pubkey::Pubkey;

    let payer = Keypair::new_from_array([7; 32]);
    let transactions = [64u8, 65, 96, 97]
        .into_iter()
        .map(|count| {
            let mut keys = vec![payer.pubkey()];
            keys.extend((1..count - 1).map(|i| Pubkey::from([i; 32])));
            keys.push(solana_sdk_ids::system_program::id());
            let mut transfer = 2u32.to_le_bytes().to_vec();
            transfer.extend_from_slice(&1_000_000u64.to_le_bytes());
            let message = VersionedMessage::V1(v1::Message {
                header: MessageHeader {
                    num_required_signatures: 1,
                    num_readonly_signed_accounts: 0,
                    num_readonly_unsigned_accounts: count - 2,
                },
                config: v1::TransactionConfig::empty()
                    .with_compute_unit_limit(200_000)
                    .with_loaded_accounts_data_size_limit(64 * 1024 * 1024),
                lifetime_specifier: Hash::default(),
                account_keys: keys,
                instructions: vec![CompiledInstruction {
                    program_id_index: count - 1,
                    accounts: (0..count - 1).collect(),
                    data: transfer,
                }],
            });
            let transaction = VersionedTransaction::try_new(message, &[&payer]).unwrap();
            assert!(wincode::serialize(&transaction).unwrap().len() <= v1::MAX_TRANSACTION_SIZE);
            transaction
        })
        .collect();
    vec![Entry {
        num_hashes: 1,
        hash: Hash::default(),
        transactions,
    }]
}

#[test]
fn shreds_grpc_entries_preserve_v1_account_lock_boundaries_and_watch_hits() {
    use prost::Message as _;
    use solana_pubkey::Pubkey;
    use solana_stream_sdk::{
        shredstream_proto::Entry as GrpcEntry,
        txn::{detect_program_hit, ProgramWatchConfig},
    };

    let expected = account_lock_entries();
    let envelope = GrpcEntry {
        slot: 42,
        entries: wincode::serialize(&expected).unwrap(),
    };
    let envelope = GrpcEntry::decode(envelope.encode_to_vec().as_slice()).unwrap();
    let entries = decode_entries(&envelope.entries).unwrap();
    assert_eq!(entries, expected);
    for (transaction, count) in entries[0].transactions.iter().zip([64u8, 65, 96, 97]) {
        // The 5.x transaction verifier also runs its 64-address sanitizer.
        // Check the fixture's single Ed25519 signature independently of bank policy.
        assert_eq!(transaction.message.header().num_required_signatures, 1);
        assert_eq!(transaction.signatures.len(), 1);
        assert!(transaction.signatures[0].verify(
            transaction.message.static_account_keys()[0].as_ref(),
            &transaction.message.serialize()
        ));
        let authority = Pubkey::from([count - 2; 32]);
        let config =
            ProgramWatchConfig::new(vec![solana_sdk_ids::system_program::id()], vec![authority]);
        let hit = detect_program_hit(transaction, &config).expect("both watched keys present");
        assert!(hit.program_hit && hit.authority_hit);
        assert_eq!(hit.signature, transaction.signatures[0]);
    }
}

#[cfg(feature = "udp")]
#[test]
fn udp_reassembly_preserves_mixed_transactions_across_fec_sets() {
    use solana_ledger::shred::{ProcessShredsStats, ReedSolomonCache, Shred, Shredder};
    let keypair = Keypair::new_from_array([8; 32]);
    let mut expected = vec![mixed_entries().pop().unwrap(); 128];
    expected.extend(account_lock_entries());
    let shredder = Shredder::new(2, 1, 0, 42).unwrap();
    let mut stats = ProcessShredsStats::default();
    let cache = ReedSolomonCache::default();
    let shreds: Vec<_> = shredder
        .make_merkle_shreds_from_entries(
            &keypair,
            &expected,
            true,
            Hash::default(),
            0,
            0,
            &cache,
            &mut stats,
        )
        .into_iter()
        .filter(Shred::is_data)
        .map(|shred| {
            solana_stream_sdk::shred::Shred::new_from_serialized_shred(shred.payload().to_vec())
                .unwrap()
        })
        .collect();
    assert!(shreds.len() > 32, "fixture must cross an FEC boundary");
    assert_eq!(
        solana_stream_sdk::deshred_shreds_to_entries(&shreds).unwrap(),
        expected
    );
}
