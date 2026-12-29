//! Ergonomic server-side filter builders shared across Shredstream gRPC (`SubscribeEntries`)
//! and Shreds QUIC (`erpc-shreds-quic-v1`).
//!
//! Both transports evaluate the exact same pre-execution `SubscribeEntriesRequest` protobuf rules
//! on the load balancer before transmission (`vote`, `account_include`, `account_exclude`,
//! `account_required`, `signature`, and `accounts.account`).

use std::collections::HashMap;

use prost::Message;

use crate::shredstream_proto::{
    CommitmentLevel, SubscribeEntriesRequest, SubscribeRequestFilterAccounts,
    SubscribeRequestFilterTransactions,
};

/// One named conjunctive transaction filter clause (`OR`-combined across clauses in [`ShredsFilter`]).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ShredsTxFilter {
    /// `Some(false)` excludes consensus `Vote1111...` transactions; `Some(true)` keeps only votes.
    pub vote: Option<bool>,
    /// Match if the transaction references ANY listed base58 address (`OR`).
    pub account_include: Vec<String>,
    /// Drop if the transaction references ANY listed base58 address (`NOT`).
    pub account_exclude: Vec<String>,
    /// Match only if the transaction references EVERY listed base58 address (`AND`).
    pub account_required: Vec<String>,
    /// Match a single base58 transaction signature.
    pub signature: Option<String>,
}

impl ShredsTxFilter {
    /// Starts an empty transaction filter clause.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a transaction filter clause that excludes consensus vote transactions (`vote = false`).
    #[must_use]
    pub fn non_vote() -> Self {
        Self {
            vote: Some(false),
            ..Self::default()
        }
    }

    /// Sets `vote` filtering (`false` excludes vote transactions; `true` keeps only votes).
    #[must_use]
    pub const fn vote(mut self, include_votes: bool) -> Self {
        self.vote = Some(include_votes);
        self
    }

    /// Excludes consensus vote transactions (`vote = false`).
    #[must_use]
    pub const fn exclude_votes(mut self) -> Self {
        self.vote = Some(false);
        self
    }

    /// Matches transactions touching ANY of the provided base58 public keys.
    #[must_use]
    pub fn include<I, S>(mut self, pubkeys: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.account_include
            .extend(pubkeys.into_iter().map(Into::into));
        self
    }

    /// Excludes transactions touching ANY of the provided base58 public keys.
    #[must_use]
    pub fn exclude<I, S>(mut self, pubkeys: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.account_exclude
            .extend(pubkeys.into_iter().map(Into::into));
        self
    }

    /// Requires transactions to touch ALL of the provided base58 public keys.
    #[must_use]
    pub fn required<I, S>(mut self, pubkeys: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.account_required
            .extend(pubkeys.into_iter().map(Into::into));
        self
    }

    /// Matches a specific base58 transaction signature.
    #[must_use]
    pub fn signature(mut self, sig: impl Into<String>) -> Self {
        self.signature = Some(sig.into());
        self
    }

    fn into_proto(self) -> SubscribeRequestFilterTransactions {
        SubscribeRequestFilterTransactions {
            vote: self.vote,
            account_include: self.account_include,
            account_exclude: self.account_exclude,
            signature: self.signature,
            account_required: self.account_required,
        }
    }
}

/// Unified server-side filter builder usable with both [`crate::ShredstreamClient`] (gRPC)
/// and [`crate::ShredsQuicClient`] (QUIC).
///
/// # Examples
/// ```
/// use solana_stream_sdk::ShredsFilter;
///
/// // Strip consensus vote transactions across the entire network:
/// let vote_off = ShredsFilter::non_vote();
///
/// // Watch specific program(s) while excluding consensus votes:
/// let pump = ShredsFilter::for_accounts(["6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P"]);
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShredsFilter {
    explicit: bool,
    raw_request: Option<SubscribeEntriesRequest>,
    accounts: Vec<String>,
    clauses: Vec<(String, ShredsTxFilter)>,
}

impl ShredsFilter {
    /// Creates an implicit default filter:
    /// - On Shredstream gRPC: unfiltered entry stream (`{}`).
    /// - On Shreds QUIC: server-default non-vote transaction stream.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Explicitly requests all transactions including consensus votes (`{}` explicit request).
    #[must_use]
    pub fn unfiltered() -> Self {
        Self {
            explicit: true,
            raw_request: Some(SubscribeEntriesRequest {
                accounts: HashMap::new(),
                transactions: HashMap::new(),
                slots: HashMap::new(),
                commitment: Some(CommitmentLevel::Processed as i32),
            }),
            ..Self::default()
        }
    }

    /// Excludes consensus `Vote1111...` transactions and empty tick frames on the server.
    #[must_use]
    pub fn non_vote() -> Self {
        Self::default().with_clause("non_vote", ShredsTxFilter::non_vote())
    }

    /// Matches non-vote transactions referencing ANY of `pubkeys` (`vote = false` + `account_include`).
    #[must_use]
    pub fn for_accounts<I, S>(pubkeys: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::default().with_clause("target", ShredsTxFilter::non_vote().include(pubkeys))
    }

    /// Wraps an existing [`SubscribeEntriesRequest`] verbatim.
    #[must_use]
    pub fn from_entries_request(request: SubscribeEntriesRequest) -> Self {
        Self {
            explicit: true,
            raw_request: Some(request),
            ..Self::default()
        }
    }

    /// Excludes consensus vote transactions on the primary filter clause.
    #[must_use]
    pub fn exclude_votes(mut self) -> Self {
        self.explicit = true;
        self.primary_clause_mut().vote = Some(false);
        self
    }

    /// Sets `vote` on the primary filter clause (`true` = votes only, `false` = exclude votes).
    #[must_use]
    pub fn vote(mut self, include_votes: bool) -> Self {
        self.explicit = true;
        self.primary_clause_mut().vote = Some(include_votes);
        self
    }

    /// Adds `account_include` public keys (`OR`) to the primary filter clause.
    #[must_use]
    pub fn account_include<I, S>(mut self, pubkeys: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.explicit = true;
        self.primary_clause_mut()
            .account_include
            .extend(pubkeys.into_iter().map(Into::into));
        self
    }

    /// Adds `account_exclude` public keys (`NOT`) to the primary filter clause.
    #[must_use]
    pub fn account_exclude<I, S>(mut self, pubkeys: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.explicit = true;
        self.primary_clause_mut()
            .account_exclude
            .extend(pubkeys.into_iter().map(Into::into));
        self
    }

    /// Adds `account_required` public keys (`AND`) to the primary filter clause.
    #[must_use]
    pub fn account_required<I, S>(mut self, pubkeys: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.explicit = true;
        self.primary_clause_mut()
            .account_required
            .extend(pubkeys.into_iter().map(Into::into));
        self
    }

    /// Matches a single base58 transaction signature on the primary filter clause.
    #[must_use]
    pub fn signature(mut self, sig: impl Into<String>) -> Self {
        self.explicit = true;
        self.primary_clause_mut().signature = Some(sig.into());
        self
    }

    /// Adds a named disjunctive (`OR`) transaction filter clause.
    #[must_use]
    pub fn with_clause(mut self, name: impl Into<String>, clause: ShredsTxFilter) -> Self {
        self.explicit = true;
        self.raw_request = None;
        self.clauses.push((name.into(), clause));
        self
    }

    /// Adds watched static account addresses via `accounts.default.account`.
    #[must_use]
    pub fn with_watched_accounts<I, S>(mut self, accounts: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.explicit = true;
        self.raw_request = None;
        self.accounts.extend(accounts.into_iter().map(Into::into));
        self
    }

    fn primary_clause_mut(&mut self) -> &mut ShredsTxFilter {
        self.raw_request = None;
        if self.clauses.is_empty() {
            self.clauses
                .push(("default".to_owned(), ShredsTxFilter::default()));
        }
        &mut self.clauses[0].1
    }

    /// Converts this filter into a [`SubscribeEntriesRequest`] for Shredstream gRPC.
    #[must_use]
    pub fn to_entries_request(&self) -> SubscribeEntriesRequest {
        if let Some(req) = &self.raw_request {
            return req.clone();
        }
        let mut accounts = HashMap::new();
        if !self.accounts.is_empty() {
            accounts.insert(
                "default".to_owned(),
                SubscribeRequestFilterAccounts {
                    account: self.accounts.clone(),
                    owner: Vec::new(),
                    filters: Vec::new(),
                    nonempty_txn_signature: None,
                },
            );
        }
        let mut transactions = HashMap::new();
        for (name, clause) in &self.clauses {
            transactions.insert(name.clone(), clause.clone().into_proto());
        }
        SubscribeEntriesRequest {
            accounts,
            transactions,
            slots: HashMap::new(),
            commitment: Some(CommitmentLevel::Processed as i32),
        }
    }

    /// Encodes the explicit filter into `SubscribeEntriesRequest` protobuf bytes for Shreds QUIC
    /// (`None` leaves the QUIC server's default non-vote filter implicit).
    #[must_use]
    pub fn to_quic_proto_bytes(&self) -> Option<Vec<u8>> {
        if !self.explicit {
            return None;
        }
        Some(self.to_entries_request().encode_to_vec())
    }
}

impl From<ShredsFilter> for SubscribeEntriesRequest {
    fn from(filter: ShredsFilter) -> Self {
        filter.to_entries_request()
    }
}

impl From<SubscribeEntriesRequest> for ShredsFilter {
    fn from(request: SubscribeEntriesRequest) -> Self {
        Self::from_entries_request(request)
    }
}
