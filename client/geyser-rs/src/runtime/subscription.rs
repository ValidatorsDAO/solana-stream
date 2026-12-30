use std::collections::HashMap;

use crate::utils::config::{commitment_from_str, Config};
use solana_stream_sdk::{
    GeyserSubscribeRequest, GeyserSubscribeRequestFilterAccounts,
    GeyserSubscribeRequestFilterBlocks, GeyserSubscribeRequestFilterBlocksMeta,
    GeyserSubscribeRequestFilterEntry, GeyserSubscribeRequestFilterSlots,
    GeyserSubscribeRequestFilterTransactions,
};

fn collect_filters<V, T>(map: &HashMap<String, V>) -> HashMap<String, T>
where
    for<'a> T: From<&'a V>,
{
    map.iter().map(|(k, v)| (k.clone(), T::from(v))).collect()
}

pub fn build_subscribe_request(config: &Config) -> GeyserSubscribeRequest {
    GeyserSubscribeRequest {
        commitment: config.commitment.as_deref().map(commitment_from_str),
        transactions: collect_filters::<_, GeyserSubscribeRequestFilterTransactions>(
            &config.transactions,
        ),
        accounts: collect_filters::<_, GeyserSubscribeRequestFilterAccounts>(&config.accounts),
        slots: collect_filters::<_, GeyserSubscribeRequestFilterSlots>(&config.slots),
        blocks: collect_filters::<_, GeyserSubscribeRequestFilterBlocks>(&config.blocks),
        blocks_meta: collect_filters::<_, GeyserSubscribeRequestFilterBlocksMeta>(
            &config.blocks_meta,
        ),
        entry: collect_filters::<_, GeyserSubscribeRequestFilterEntry>(&config.entry),
        transactions_status: Default::default(),
        block_footer: Default::default(),
        accounts_data_slice: vec![],
        from_slot: None,
        ping: None,
    }
}
