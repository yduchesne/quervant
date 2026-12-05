//! The narrow, sanitized key-value seam (D02 §6.1).
//!
//! The catalog store is generic over [`Kv`]. Exactly two operations exist:
//! a bounded linearizable/historical `range` and an atomic `txn` with an empty
//! failure branch. Every backend failure is reduced to a sanitized
//! [`KvFailure`]; raw Tonic/etcd-client types never cross this boundary.

use std::future::Future;
use std::pin::Pin;

/// A bounded range or exact-key read request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RangeSpec {
    pub(crate) start: Vec<u8>,
    pub(crate) end: Option<Vec<u8>>,
    pub(crate) revision: Option<i64>,
    pub(crate) limit: i64,
}

impl RangeSpec {
    /// Exact single-key read at the given pinned revision (`None` = latest).
    pub(crate) fn exact(key: Vec<u8>, revision: Option<i64>) -> Self {
        Self {
            start: key,
            end: None,
            revision,
            limit: 1,
        }
    }

    /// Prefix read at a pinned revision with an explicit bounded limit.
    pub(crate) fn prefix(prefix: &[u8], revision: Option<i64>, limit: i64) -> Self {
        Self {
            start: prefix.to_vec(),
            end: Some(prefix_end(prefix)),
            revision,
            limit,
        }
    }

    /// Read from `start` (inclusive) up to `end` (exclusive).
    pub(crate) fn bounded(start: Vec<u8>, end: Vec<u8>, revision: Option<i64>, limit: i64) -> Self {
        Self {
            start,
            end: Some(end),
            revision,
            limit,
        }
    }

    /// Basic structural validation independent of the backend.
    pub(crate) fn validate(&self) -> Result<(), KvFailure> {
        if self.start.is_empty() || self.start.len() > MAX_KEY_BYTES {
            return Err(KvFailure::InvalidResponse);
        }
        if self.limit <= 0 || self.limit > MAX_RANGE_PAIRS {
            return Err(KvFailure::InvalidResponse);
        }
        if let Some(revision) = self.revision
            && revision <= 0
        {
            return Err(KvFailure::InvalidResponse);
        }
        match &self.end {
            None => {
                // An exact-key read may only ever request a single record.
                if self.limit != 1 {
                    return Err(KvFailure::InvalidResponse);
                }
            }
            Some(end) => {
                if end.is_empty() || end.len() > MAX_KEY_BYTES || end <= &self.start {
                    return Err(KvFailure::InvalidResponse);
                }
            }
        }
        Ok(())
    }
}

/// One key-value pair including its MVCC metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KvPair {
    pub(crate) key: Vec<u8>,
    pub(crate) value: Vec<u8>,
    pub(crate) create_revision: i64,
    pub(crate) mod_revision: i64,
    pub(crate) version: i64,
    pub(crate) lease: i64,
}

/// A validated range reply header plus bounded pairs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RangeReply {
    pub(crate) native_cluster_id: u64,
    pub(crate) revision: i64,
    pub(crate) pairs: Vec<KvPair>,
    pub(crate) more: bool,
}

/// One compare precondition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CompareSpec {
    /// `Version(key) == value`.
    VersionEq(Vec<u8>, i64),
    /// `ModRevision(key) == value`.
    ModRevisionEq(Vec<u8>, i64),
    /// `Value(key) == bytes`.
    ValueEq(Vec<u8>, Vec<u8>),
    /// Every key under `prefix` has version zero (absent across the range).
    PrefixVersionZero(Vec<u8>),
}

/// One write operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WriteSpec {
    /// Put a key with no lease.
    Put(Vec<u8>, Vec<u8>),
    /// Delete one exact key.
    DeleteExact(Vec<u8>),
}

/// An atomic transaction with an empty failure branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TxnSpec {
    pub(crate) compares: Vec<CompareSpec>,
    pub(crate) success: Vec<WriteSpec>,
}

impl TxnSpec {
    /// Structural limits: 1..=16 compares, 1..=8 writes, 256-byte keys, and at
    /// most 256 KiB of key/value input.
    pub(crate) fn validate(&self) -> Result<(), KvFailure> {
        if self.compares.is_empty()
            || self.compares.len() > 16
            || self.success.is_empty()
            || self.success.len() > 8
        {
            return Err(KvFailure::InvalidResponse);
        }
        let mut total = 0usize;
        for compare in &self.compares {
            let (key, value) = match compare {
                CompareSpec::VersionEq(key, expected) => {
                    if *expected < 0 {
                        return Err(KvFailure::InvalidResponse);
                    }
                    (key, None)
                }
                CompareSpec::ModRevisionEq(key, expected) => {
                    if *expected <= 0 {
                        return Err(KvFailure::InvalidResponse);
                    }
                    (key, None)
                }
                CompareSpec::ValueEq(key, value) => (key, Some(value)),
                CompareSpec::PrefixVersionZero(key) => (key, None),
            };
            if key.is_empty() || key.len() > MAX_KEY_BYTES {
                return Err(KvFailure::InvalidResponse);
            }
            total = total
                .checked_add(key.len())
                .ok_or(KvFailure::InvalidResponse)?;
            if let Some(value) = value {
                if value.len() > MAX_VALUE_BYTES {
                    return Err(KvFailure::InvalidResponse);
                }
                total = total
                    .checked_add(value.len())
                    .ok_or(KvFailure::InvalidResponse)?;
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        for write in &self.success {
            let key = match write {
                WriteSpec::Put(key, value) => {
                    if value.len() > MAX_VALUE_BYTES {
                        return Err(KvFailure::InvalidResponse);
                    }
                    total = total
                        .checked_add(key.len())
                        .and_then(|sum| sum.checked_add(value.len()))
                        .ok_or(KvFailure::InvalidResponse)?;
                    key
                }
                WriteSpec::DeleteExact(key) => {
                    total = total
                        .checked_add(key.len())
                        .ok_or(KvFailure::InvalidResponse)?;
                    key
                }
            };
            if key.is_empty() || key.len() > MAX_KEY_BYTES {
                return Err(KvFailure::InvalidResponse);
            }
            if !seen.insert(key.clone()) {
                return Err(KvFailure::InvalidResponse);
            }
        }
        if total > MAX_TXN_BYTES {
            return Err(KvFailure::InvalidResponse);
        }
        Ok(())
    }
}

/// Maximum key bytes in one catalog request.
pub(crate) const MAX_KEY_BYTES: usize = 256;
/// Maximum range/page pairs in one catalog request.
pub(crate) const MAX_RANGE_PAIRS: i64 = 33;

/// Maximum single catalog value/record bytes.
pub(crate) const MAX_VALUE_BYTES: usize = 65_536;
/// Maximum aggregate transaction input bytes.
pub(crate) const MAX_TXN_BYTES: usize = 256 * 1024;

/// A validated transaction result header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TxnReply {
    pub(crate) native_cluster_id: u64,
    pub(crate) revision: i64,
    pub(crate) succeeded: bool,
}

/// Sanitized backend failure. Never carries a raw message or value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KvFailure {
    Deadline,
    Unavailable,
    PermissionDenied,
    Compacted,
    InvalidResponse,
}

/// The catalog's only backend seam.
pub(crate) trait Kv {
    fn range<'a>(
        &'a mut self,
        spec: RangeSpec,
    ) -> Pin<Box<dyn Future<Output = Result<RangeReply, KvFailure>> + Send + 'a>>;

    fn txn<'a>(
        &'a mut self,
        spec: TxnSpec,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>;
}

/// Lexicographic successor of a byte prefix (the etcd prefix-range end key).
///
/// Increments the final non-`0xFF` byte and truncates; a fixed ASCII prefix
/// ending in `/` therefore yields `0`. Returns `None` only for the all-`0xFF`
/// prefix, which the catalog never constructs.
#[must_use]
pub(crate) fn prefix_end(prefix: &[u8]) -> Vec<u8> {
    let mut end = prefix.to_vec();
    while let Some(last) = end.last_mut() {
        if *last == 0xFF {
            end.pop();
        } else {
            *last += 1;
            return end;
        }
    }
    // Unreachable for catalog prefixes; an empty end means "from key to end".
    end
}
