//! The checks of the official client on a request, in its words. A server might let such a
//! request through and send something else than the application asked for.

use napi::Result;
use solana_stream_sdk::{
    yellowstone_grpc_proto::geyser::{
        subscribe_request_filter_accounts_filter::Filter, CuckooFilter, CuckooHashAlgorithm,
        SubscribeRequest,
    },
    GEYSER_RECONNECT_FILTER_KEY as RESERVED,
};

use super::options::invalid;

pub fn decode(request: &[u8]) -> Result<SubscribeRequest> {
    let request = super::decode(request)?;
    let checked = check(&request);
    checked.map_err(|problem| invalid(&format!("invalid subscribe request{problem}")))?;
    Ok(request)
}

fn check(request: &SubscribeRequest) -> std::result::Result<(), String> {
    let mut names = (request.accounts.keys())
        .chain(request.slots.keys())
        .chain(request.transactions.keys())
        .chain(request.transactions_status.keys())
        .chain(request.blocks.keys())
        .chain(request.blocks_meta.keys())
        .chain(request.entry.keys())
        .chain(request.block_footer.keys());
    if names.any(|name| name == RESERVED) {
        return Err(format!(": filter name {RESERVED} is reserved"));
    }

    for (name, accounts) in &request.accounts {
        let missing = |filter: &Option<Filter>| match filter {
            None => Some(("", "filter")),
            Some(Filter::Memcmp(filter)) if filter.data.is_none() => {
                Some((".memcmp.data", "memcmp filter data"))
            }
            Some(Filter::Lamports(filter)) if filter.cmp.is_none() => {
                Some((".lamports.cmp", "lamports comparator"))
            }
            Some(_) => None,
        };
        for (index, filter) in accounts.filters.iter().enumerate() {
            if let Some((field, what)) = missing(&filter.filter) {
                let path = format!("accounts[\"{name}\"].filters[{index}]{field}");
                return Err(format!(" at {path}: {what} should be defined"));
            }
        }
    }

    let accounts = (request.accounts.iter())
        .map(|(name, filter)| ("accounts", name, &filter.cuckoo_accounts_filter));
    let transactions = (request.transactions.iter())
        .map(|(name, filter)| ("transactions", name, &filter.cuckoo_account_include));
    let statuses = (request.transactions_status.iter())
        .map(|(name, filter)| ("transactionsStatus", name, &filter.cuckoo_account_include));
    let blocks = (request.blocks.iter())
        .map(|(name, filter)| ("blocks", name, &filter.cuckoo_account_include));
    for (group, name, filter) in accounts.chain(transactions).chain(statuses).chain(blocks) {
        if let Some(problem) = filter.as_ref().and_then(cuckoo_problem) {
            let field = match group {
                "accounts" => "cuckooAccountsFilter",
                _ => "cuckooAccountInclude",
            };
            return Err(format!(" at {group}[\"{name}\"].{field}: {problem}"));
        }
    }
    Ok(())
}

fn cuckoo_problem(filter: &CuckooFilter) -> Option<String> {
    let buckets = filter.bucket_count;
    // Four fingerprints of two bytes in each.
    let bytes = u64::from(buckets) * 8;
    if filter.hash_algorithm != CuckooHashAlgorithm::SipHash as i32 {
        let algorithm = filter.hash_algorithm;
        Some(format!("unsupported cuckoo hash algorithm {algorithm}"))
    } else if filter.entries_per_bucket != 4 {
        let entries = filter.entries_per_bucket;
        Some(format!(
            "cuckoo entriesPerBucket should be 4, got {entries}"
        ))
    } else if filter.fingerprint_bits != 16 {
        let bits = filter.fingerprint_bits;
        Some(format!("cuckoo fingerprintBits should be 16, got {bits}"))
    } else if !buckets.is_power_of_two() {
        Some(format!(
            "cuckoo bucketCount should be a non-zero power of two, got {buckets}"
        ))
    } else if filter.data.len() as u64 != bytes {
        let got = filter.data.len();
        Some(format!(
            "cuckoo data length should be {bytes} bytes, got {got}"
        ))
    } else {
        None
    }
}
