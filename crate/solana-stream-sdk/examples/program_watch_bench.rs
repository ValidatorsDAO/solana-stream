//! CPU-only benchmark of the built-in program watcher on decoded transactions.
//! Run with `cargo run -p solana-stream-sdk --release --example program_watch_bench`.
use solana_message::{compiled_instruction::CompiledInstruction, Message, VersionedMessage};
use solana_pubkey::Pubkey;
use solana_stream_sdk::{
    txn::{detect_program_hit, ProgramWatchConfig},
    VersionedTransaction,
};
use std::{hint::black_box, time::Instant};

fn main() {
    let program = Pubkey::new_from_array([1; 32]);
    let other = Pubkey::new_from_array([2; 32]);
    let mint = Pubkey::new_from_array([3; 32]);
    let cfg = ProgramWatchConfig::new(vec![program], vec![]);
    let tx = |pid| VersionedTransaction {
        signatures: vec![Default::default()],
        message: VersionedMessage::Legacy(Message {
            account_keys: vec![mint, pid],
            instructions: vec![CompiledInstruction {
                program_id_index: 1,
                accounts: vec![0, 0, 0],
                data: vec![0x66, 0x06, 0x3d, 0x12, 0x01, 0xda, 0xeb, 0xea],
            }],
            ..Message::default()
        }),
    };
    let hit = tx(program);
    let miss = tx(other);
    let mut samples = Vec::with_capacity(20_000);

    for percent in [0, 10, 100] {
        samples.clear();
        let mut hits = 0;

        for batch in 0..21_000 {
            let start = Instant::now();

            for index in 0..100 {
                let input = if index < percent { &hit } else { &miss };

                if let Some(result) =
                    black_box(detect_program_hit(black_box(input), black_box(&cfg)))
                {
                    assert_eq!(result.mints.first().map(|m| m.mint), Some(mint));
                    hits += 1;
                }
            }

            if batch >= 1_000 {
                samples.push(start.elapsed().as_nanos());
            }
        }

        assert_eq!(hits, 21_000 * percent);
        let ns = samples.iter().sum::<u128>();
        samples.sort_unstable();
        let quantile = |per_mille| samples[samples.len() * per_mille / 1000usize - 1];
        println!(
            "{percent}% matches: {:.2} M transactions/s, 100-transaction batches p50/p95/p99/p99.9 {}/{}/{}/{} ns",
            2_000_000_000.0 / ns as f64,
            quantile(500), quantile(950), quantile(990), quantile(999),
        );
    }
}
