//! The SDK's shred decoder (`solana_stream_sdk::shred`) against `solana-ledger` 4.5.2,
//! the code an Agave validator runs, on the same bytes: shreds Agave's `Shredder` makes,
//! the same shreds corrupted byte by byte, and random bytes.
//!
//! For each input both sides must agree on: accept or reject (and why), every header
//! field (flags and variant byte included), `sanitize`, the Merkle root, the chained
//! Merkle root, the retransmitter signature, the leader signature check (decoded, and
//! Agave's `verify_shred_cpu` on the packet) with the right and a wrong key, every
//! packet-level reader, and `deshred`. Where solana-ledger keeps a reader private, the
//! test reads the bytes itself. Keys and inputs come from a seeded source, so counts and
//! failures repeat from run to run.
//!
//! `cargo test -p solana-stream-sdk --features udp --test shred_differential -- --nocapture`
//! prints how many inputs each test compared.

mod damaged;
mod damaged_limits;
mod decoders;
mod inputs;
mod packet;
mod signature;
mod whole;
mod whole_edges;
