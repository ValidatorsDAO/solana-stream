//! Fixed 32:32 erasure batches, following Agave v4.5.0-rc.1's
//! `ledger/src/shred/{filter,merkle}.rs`.

use super::*;
use bytes::Bytes;
use solana_hash::Hash;

mod layout;

pub(crate) use layout::FecData;
use layout::{DATA, TOTAL};

fn fill_common_payload(
    bytes: &mut [u8],
    reference: &Shred,
    chain: &Hash,
    code_variant: ShredVariant,
    pos: usize,
    end: usize,
    received: Option<&Shred>,
) {
    let coding = pos >= DATA;
    bytes[..SIZE_OF_SIGNATURE].copy_from_slice(reference.signature().as_ref());
    bytes[end..end + SIZE_OF_MERKLE_ROOT].copy_from_slice(chain.as_ref());

    if coding {
        let position = pos - DATA;
        let idx = reference.fec_set_index() + position as u32;
        bytes[64] = code_variant.into();
        bytes[65..73].copy_from_slice(&reference.slot().to_le_bytes());
        bytes[73..77].copy_from_slice(&idx.to_le_bytes());
        bytes[77..79].copy_from_slice(&reference.version().to_le_bytes());
        bytes[79..83].copy_from_slice(&reference.fec_set_index().to_le_bytes());
        bytes[83..85].copy_from_slice(&(DATA as u16).to_le_bytes());
        bytes[85..87].copy_from_slice(&((TOTAL - DATA) as u16).to_le_bytes());
        bytes[87..89].copy_from_slice(&(position as u16).to_le_bytes());
    }

    if let Some(shred) = received {
        let start = if coding {
            SIZE_OF_CODING_SHRED_HEADERS
        } else {
            SIZE_OF_SIGNATURE
        };
        bytes[start..end].copy_from_slice(&shred.payload()[start..end]);
    }
}

fn verify_and_attach_proofs(
    pos: usize,
    bytes: &mut [u8],
    end: usize,
    received: Option<&Shred>,
    tree: &[Hash; 2 * TOTAL],
) -> Result<(), ShredError> {
    let coding = pos >= DATA;
    let proof_start = end + SIZE_OF_MERKLE_ROOT;

    if let Some(shred) = received {
        // Extra parity supplied by the caller must match the re-encoding.
        if shred.payload()[SIZE_OF_SIGNATURE..proof_start] != bytes[SIZE_OF_SIGNATURE..proof_start]
        {
            return Err(ShredError::InconsistentFecSet);
        }
    }

    let mut node = TOTAL + pos;
    for offset in 0..PROOF_ENTRIES_FOR_32_32_BATCH as usize {
        let start = proof_start + offset * SIZE_OF_MERKLE_PROOF_ENTRY;
        let expected = &tree[node ^ 1].as_ref()[..SIZE_OF_MERKLE_PROOF_ENTRY];
        if let Some(shred) = received {
            if &shred.payload()[start..start + SIZE_OF_MERKLE_PROOF_ENTRY] != expected {
                return Err(ShredError::InconsistentFecSet);
            }
        } else if !coding {
            bytes[start..start + SIZE_OF_MERKLE_PROOF_ENTRY].copy_from_slice(expected);
        }
        node >>= 1;
    }

    Ok(())
}

/// Verify a fixed FEC set against its committed Merkle root and return all 32
/// data shreds in index order. Accepts 32–64 distinct, sanitized data/coding shreds.
/// Validates received and reconstructed headers, data padding and parity even
/// when all data shreds arrived. Signatures can differ over the same root.
/// Authenticate input shreds against the trusted slot leader before calling
/// this function if leader authenticity is required.
pub fn recover_fec_set<'a>(
    shreds: impl IntoIterator<Item = &'a Shred>,
) -> Result<Vec<Shred>, ShredError> {
    let bad = ShredError::InconsistentFecSet;
    let mut inputs = shreds.into_iter();
    let reference = inputs.next().ok_or(ShredError::TooFewDataShards)?;
    reference.check_simd0504()?;

    let resigned = reference.variant().resigned();
    let data_variant = ShredVariant::MerkleData {
        proof_size: PROOF_ENTRIES_FOR_32_32_BATCH,
        resigned,
    };
    let code_variant = ShredVariant::MerkleCode {
        proof_size: PROOF_ENTRIES_FOR_32_32_BATCH,
        resigned,
    };

    let mut received = [None; TOTAL];
    let chain = reference.chained_merkle_root()?;
    let root = reference.merkle_root()?;
    let mut count = 0;

    for shred in std::iter::once(reference).chain(inputs) {
        shred.check_simd0504()?;
        if shred.slot() != reference.slot()
            || shred.version() != reference.version()
            || shred.fec_set_index() != reference.fec_set_index()
            || shred.variant().resigned() != resigned
            || shred.chained_merkle_root()? != chain
        {
            return Err(bad);
        }
        let pos = (shred.index() - reference.fec_set_index()) as usize
            + if shred.is_code() { DATA } else { 0 };
        if received[pos].replace(shred).is_some() {
            return Err(bad);
        }
        count += 1;
    }

    if count < DATA {
        return Err(ShredError::TooFewDataShards);
    }

    let data_end = get_chained_merkle_root_offset(
        DATA_SHRED_PAYLOAD_SIZE,
        SIZE_OF_DATA_SHRED_HEADERS,
        data_variant.proof_size(),
        resigned,
    )?;
    let code_end = get_chained_merkle_root_offset(
        CODE_SHRED_PAYLOAD_SIZE,
        SIZE_OF_CODING_SHRED_HEADERS,
        code_variant.proof_size(),
        resigned,
    )?;

    // Two contiguous slabs (data + coding) instead of 64 separate Vec allocations.
    // The coding slab is dropped as soon as the Merkle tree is checked; reconstructed
    // data shreds share zero-copy slices of `data_slab`.
    let mut data_slab = vec![0u8; DATA * DATA_SHRED_PAYLOAD_SIZE];
    let mut code_slab = vec![0u8; (TOTAL - DATA) * CODE_SHRED_PAYLOAD_SIZE];

    for (pos, bytes) in data_slab
        .as_chunks_mut::<DATA_SHRED_PAYLOAD_SIZE>()
        .0
        .iter_mut()
        .enumerate()
    {
        fill_common_payload(
            bytes,
            reference,
            &chain,
            code_variant,
            pos,
            data_end,
            received[pos],
        );
    }
    for (offset, bytes) in code_slab
        .as_chunks_mut::<CODE_SHRED_PAYLOAD_SIZE>()
        .0
        .iter_mut()
        .enumerate()
    {
        let pos = DATA + offset;
        fill_common_payload(
            bytes,
            reference,
            &chain,
            code_variant,
            pos,
            code_end,
            received[pos],
        );
    }

    let (mut known, mut missing) = (Vec::with_capacity(DATA), Vec::with_capacity(TOTAL - DATA));
    for (pos, bytes) in data_slab
        .as_chunks_mut::<DATA_SHRED_PAYLOAD_SIZE>()
        .0
        .iter_mut()
        .enumerate()
    {
        let shard = &mut bytes[SIZE_OF_SIGNATURE..data_end];
        if received[pos].is_some() && known.len() < DATA {
            known.push((pos as u8, &*shard));
        } else {
            missing.push((pos as u8, shard));
        }
    }
    for (offset, bytes) in code_slab
        .as_chunks_mut::<CODE_SHRED_PAYLOAD_SIZE>()
        .0
        .iter_mut()
        .enumerate()
    {
        let pos = DATA + offset;
        let shard = &mut bytes[SIZE_OF_CODING_SHRED_HEADERS..code_end];
        if received[pos].is_some() && known.len() < DATA {
            known.push((pos as u8, &*shard));
        } else {
            missing.push((pos as u8, shard));
        }
    }
    codec::complete(
        known.as_slice().try_into().expect("counted above"),
        missing.as_mut_slice().try_into().expect("the other half"),
    );

    // Binary heap layout: leaves occupy [64,128); the root is at 1.
    let mut tree: [Hash; 2 * TOTAL] = std::array::from_fn(|_| Hash::default());
    for (pos, bytes) in data_slab
        .as_chunks::<DATA_SHRED_PAYLOAD_SIZE>()
        .0
        .iter()
        .enumerate()
    {
        tree[TOTAL + pos] = merkle::leaf(&bytes[SIZE_OF_SIGNATURE..data_end + SIZE_OF_MERKLE_ROOT]);
    }
    for (offset, bytes) in code_slab
        .as_chunks::<CODE_SHRED_PAYLOAD_SIZE>()
        .0
        .iter()
        .enumerate()
    {
        let pos = DATA + offset;
        tree[TOTAL + pos] = merkle::leaf(&bytes[SIZE_OF_SIGNATURE..code_end + SIZE_OF_MERKLE_ROOT]);
    }
    for pos in (1..TOTAL).rev() {
        tree[pos] = merkle::join_nodes(tree[2 * pos].as_ref(), tree[2 * pos + 1].as_ref());
    }
    if tree[1] != root {
        return Err(bad);
    }

    for (pos, bytes) in data_slab
        .as_chunks_mut::<DATA_SHRED_PAYLOAD_SIZE>()
        .0
        .iter_mut()
        .enumerate()
    {
        verify_and_attach_proofs(pos, bytes, data_end, received[pos], &tree)?;
    }
    for (offset, bytes) in code_slab
        .as_chunks_mut::<CODE_SHRED_PAYLOAD_SIZE>()
        .0
        .iter_mut()
        .enumerate()
    {
        verify_and_attach_proofs(
            DATA + offset,
            bytes,
            code_end,
            received[DATA + offset],
            &tree,
        )?;
    }
    drop(code_slab);

    let data_bytes = Bytes::from(data_slab);
    let mut data_shreds = Vec::with_capacity(DATA);
    let mut layout = FecData::default();

    for (pos, received_shred) in received.iter().enumerate().take(DATA) {
        let data = match received_shred {
            Some(original) => (*original).clone(),
            None => {
                let start = pos * DATA_SHRED_PAYLOAD_SIZE;
                Shred::from_payload_bytes(data_bytes.slice(start..start + DATA_SHRED_PAYLOAD_SIZE))?
            }
        };
        data.check_simd0504()?;
        if data.slot() != reference.slot()
            || data.version() != reference.version()
            || data.fec_set_index() != reference.fec_set_index()
            || data.index() != reference.fec_set_index() + pos as u32
            || data.variant() != data_variant
        {
            return Err(bad);
        }
        let Shred::ShredData(shred) = &data else {
            return Err(bad);
        };
        layout.observe(shred)?;
        data_shreds.push(data);
    }

    Ok(data_shreds)
}
