//! The request as JSON, and what it becomes on the wire.

use napi::{Error, Result};
use napi_derive::napi;
use serde::Deserialize;
use solana_stream_sdk::{
    CommitmentLevel as SDKCommitmentLevel, SubscribeEntriesRequest, SubscribeRequestFilterAccounts,
    SubscribeRequestFilterSlots, SubscribeRequestFilterTransactions,
};
use std::collections::HashMap;

#[napi]
#[derive(Deserialize)]
pub enum CommitmentLevel {
    Processed,
    Confirmed,
    Finalized,
}

impl From<CommitmentLevel> for SDKCommitmentLevel {
    fn from(level: CommitmentLevel) -> Self {
        match level {
            CommitmentLevel::Processed => SDKCommitmentLevel::Processed,
            CommitmentLevel::Confirmed => SDKCommitmentLevel::Confirmed,
            CommitmentLevel::Finalized => SDKCommitmentLevel::Finalized,
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SimpleFilterAccounts {
    #[serde(default)]
    pub account: Vec<String>,
    #[serde(default)]
    pub owner: Vec<String>,
    /// Accepted, and not sent.
    #[allow(dead_code)]
    #[serde(default)]
    pub filters: Vec<String>,
    #[serde(default)]
    pub nonempty_txn_signature: Option<bool>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SimpleFilterTransactions {
    #[serde(default)]
    pub vote: Option<bool>,
    #[serde(default)]
    pub account_include: Vec<String>,
    #[serde(default)]
    pub account_exclude: Vec<String>,
    #[serde(default)]
    pub signature: Option<String>,
    #[serde(default)]
    pub account_required: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SimpleFilterSlots {
    #[serde(default)]
    pub filter_by_commitment: Option<bool>,
    #[serde(default)]
    pub interslot_updates: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimpleEntriesRequest {
    #[serde(default)]
    pub accounts: Option<HashMap<String, SimpleFilterAccounts>>,
    #[serde(default)]
    pub transactions: Option<HashMap<String, SimpleFilterTransactions>>,
    #[serde(default)]
    pub slots: Option<HashMap<String, SimpleFilterSlots>>,
    pub commitment: Option<CommitmentLevel>,
}

pub fn parse(json: &str) -> Result<SubscribeEntriesRequest> {
    let request: SimpleEntriesRequest = serde_json::from_str(json)
        .map_err(|e| Error::from_reason(format!("JSON parse error: {}", e)))?;

    Ok(SubscribeEntriesRequest {
        accounts: request
            .accounts
            .unwrap_or_default()
            .into_iter()
            .map(|(key, value)| {
                (
                    key,
                    SubscribeRequestFilterAccounts {
                        account: value.account,
                        owner: value.owner,
                        filters: vec![],
                        nonempty_txn_signature: Some(
                            value.nonempty_txn_signature.unwrap_or_default(),
                        ),
                    },
                )
            })
            .collect(),

        transactions: request
            .transactions
            .unwrap_or_default()
            .into_iter()
            .map(|(key, value)| {
                (
                    key,
                    SubscribeRequestFilterTransactions {
                        vote: value.vote,
                        account_include: value.account_include,
                        account_exclude: value.account_exclude,
                        signature: value.signature,
                        account_required: value.account_required,
                    },
                )
            })
            .collect(),

        slots: request
            .slots
            .unwrap_or_default()
            .into_iter()
            .map(|(key, value)| {
                (
                    key,
                    SubscribeRequestFilterSlots {
                        filter_by_commitment: value.filter_by_commitment,
                        interslot_updates: value.interslot_updates,
                    },
                )
            })
            .collect(),

        commitment: request
            .commitment
            .map(|c| SDKCommitmentLevel::from(c) as i32),
    })
}
