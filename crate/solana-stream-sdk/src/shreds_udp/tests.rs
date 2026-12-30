use crate::shred::Shred;

mod batches;
mod bench;
mod config;
mod receive;
mod receive_recovery;
mod watch;

/// The SDK's decoding of a shred Agave's `Shredder` made.
fn from_ledger(shred: solana_ledger::shred::Shred) -> Shred {
    Shred::new_from_serialized_shred(shred.payload().to_vec()).expect("Agave's shred decodes")
}
