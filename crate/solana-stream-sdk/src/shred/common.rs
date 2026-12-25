//! What the two kinds of shred share.

/// What the two shred types share (`impl_merkle_shred!` and `impl_shred_common!` in
/// `merkle.rs` and `common.rs`).
macro_rules! impl_merkle_shred {
    () => {
        /// The canonical payload: the received bytes cut to the shred's size.
        pub fn payload(&self) -> &Payload {
            &self.payload
        }

        pub fn slot(&self) -> u64 {
            self.common_header.slot
        }

        pub fn index(&self) -> u32 {
            self.common_header.index
        }

        pub fn version(&self) -> u16 {
            self.common_header.version
        }

        pub fn fec_set_index(&self) -> u32 {
            self.common_header.fec_set_index
        }

        /// The leader's signature over the Merkle root.
        pub fn signature(&self) -> &Signature {
            &self.common_header.signature
        }

        pub fn variant(&self) -> ShredVariant {
            self.common_header.variant
        }

        pub(super) fn capacity(&self) -> Result<usize, ShredError> {
            capacity(
                Self::SIZE_OF_PAYLOAD,
                Self::SIZE_OF_HEADERS,
                self.common_header.variant.proof_size(),
                self.common_header.variant.resigned(),
            )
        }

        fn proof_offset(&self) -> Result<usize, ShredError> {
            get_proof_offset(
                Self::SIZE_OF_PAYLOAD,
                Self::SIZE_OF_HEADERS,
                self.common_header.variant.proof_size(),
                self.common_header.variant.resigned(),
            )
        }

        /// `merkle_proof` in `merkle.rs`.
        fn merkle_proof(
            &self,
        ) -> Result<impl Iterator<Item = &merkle::MerkleProofEntry>, ShredError> {
            merkle::get_merkle_proof(
                &self.payload,
                self.proof_offset()?,
                self.common_header.variant.proof_size(),
            )
        }

        /// The Merkle root of the erasure batch, computed from this shred and its proof
        /// (`merkle_root` in `merkle.rs`); the leader's signature is over it.
        pub fn merkle_root(&self) -> Result<Hash, ShredError> {
            let index = self.erasure_shard_index()?;
            let proof_offset = self.proof_offset()?;
            let proof = self.merkle_proof()?;
            let node = merkle::get_merkle_node(&self.payload, SIZE_OF_SIGNATURE, proof_offset)?;
            merkle::get_merkle_root(index, node, proof)
        }

        /// The Merkle root of the previous erasure batch (`chained_merkle_root`).
        pub fn chained_merkle_root(&self) -> Result<Hash, ShredError> {
            let offset = get_chained_merkle_root_offset(
                Self::SIZE_OF_PAYLOAD,
                Self::SIZE_OF_HEADERS,
                self.common_header.variant.proof_size(),
                self.common_header.variant.resigned(),
            )?;
            self.payload
                .get(offset..offset + SIZE_OF_MERKLE_ROOT)
                .and_then(|root| <[u8; SIZE_OF_MERKLE_ROOT]>::try_from(root).ok())
                .map(Hash::new_from_array)
                .ok_or(ShredError::InvalidPayloadSize(self.payload.len()))
        }

        /// The retransmitter's signature; [`ShredError::InvalidShredVariant`] when the
        /// variant is not resigned (`retransmitter_signature`).
        pub fn retransmitter_signature(&self) -> Result<Signature, ShredError> {
            let offset = get_retransmitter_signature_offset(
                Self::SIZE_OF_PAYLOAD,
                Self::SIZE_OF_HEADERS,
                self.common_header.variant.proof_size(),
                self.common_header.variant.resigned(),
            )?;
            self.payload
                .get(offset..offset + SIZE_OF_SIGNATURE)
                .and_then(|bytes| <[u8; SIZE_OF_SIGNATURE]>::try_from(bytes).ok())
                .map(Signature::from)
                .ok_or(ShredError::InvalidPayloadSize(self.payload.len()))
        }

        /// The erasure-coded part of the payload (`erasure_shard_offsets` and
        /// `erasure_shard` in `merkle.rs`).
        fn erasure_shard(&self) -> Result<&[u8], ShredError> {
            if self.payload.len() != Self::SIZE_OF_PAYLOAD {
                return Err(ShredError::InvalidPayloadSize(self.payload.len()));
            }
            let end = Self::SIZE_OF_HEADERS + self.capacity()?;
            self.payload
                .get(Self::ERASURE_SHARD_START_OFFSET..end)
                .ok_or(ShredError::InvalidPayloadSize(self.payload.len()))
        }
    };
}
