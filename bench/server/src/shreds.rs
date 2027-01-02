//! The Shreds messages of a slot, and the gRPC service that sends them.

use solana_stream_sdk::{
    shredstream_proto::{
        shredstream_proxy_server::ShredstreamProxy, Entry, SubscribeEntriesRequest,
    },
    VersionedTransaction,
};
use tonic::{Request, Response, Status};

use crate::{updates::SAMPLE, Player, Updates};

/// The one transaction that a slot has. The signature says which slot it is. Those of the slots
/// 110 and 113 are too large for a datagram.
pub fn of_slot(slot: u64) -> VersionedTransaction {
    let mut transaction = SAMPLE[slot as usize % SAMPLE.len()].clone();
    let mut signature = <[u8; 64]>::from(transaction.signatures[0]);
    signature[..8].copy_from_slice(&slot.to_le_bytes());
    signature[8] = 0;
    transaction.signatures[0] = signature.into();
    transaction
}

/// How many addresses are in the filters, for accounts and transactions together.
pub fn addresses(request: &SubscribeEntriesRequest) -> usize {
    let accounts = request.accounts.values().map(|filter| filter.account.len());
    let transactions = request.transactions.values();
    let transactions = transactions.map(|filter| filter.account_include.len());
    accounts.chain(transactions).sum()
}

#[tonic::async_trait]
impl ShredstreamProxy for Player {
    type SubscribeEntriesStream = Updates<Entry>;

    async fn subscribe_entries(
        &self,
        request: Request<SubscribeEntriesRequest>,
    ) -> Result<Response<Self::SubscribeEntriesStream>, Status> {
        let updates = self.next(None, addresses(request.get_ref()), |slot, _| {
            // One entry: how many hashes it has, the hash and its transactions.
            let mut entries = 1u64.to_le_bytes().to_vec();
            entries.extend(1u64.to_le_bytes());
            entries.extend([0; 32]);
            entries.extend(1u64.to_le_bytes());
            entries.extend(wincode::serialize(&of_slot(slot)).unwrap());
            vec![Entry { slot, entries }]
        })?;
        Ok(Response::new(updates))
    }
}
