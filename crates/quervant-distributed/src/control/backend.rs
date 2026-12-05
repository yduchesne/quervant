//! Private control backend seam, key layout and strict deadlines (plan §4.2–4.3, §5.1).
//!
//! The control store is generic over [`ControlBackend`]. Production uses the
//! pinned etcd adapter; tests use an independent in-memory MVCC model. The
//! existing D02 `Kv` trait is forwarded for reads only: the D02 transaction path
//! is a prohibited write route inside the read-only catalog bridge.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use crate::catalog::kv::{
    Kv, KvFailure, MAX_KEY_BYTES, MAX_TXN_BYTES, MAX_VALUE_BYTES, RangeReply, RangeSpec, TxnReply,
    TxnSpec,
};

use super::types::{ControlError, ControlResult};

/// The absolute per-operation budget.
pub(crate) const OPERATION_BUDGET: Duration = Duration::from_secs(10);
/// The server-side lease TTL requested for leader/live keys.
pub(crate) const LEASE_TTL_SECONDS: i64 = 15;
/// The local safety margin before an observed lease expiry.
pub(crate) const LEASE_SAFETY_MARGIN: Duration = Duration::from_secs(3);
/// Maximum compares in one control transaction.
pub(crate) const MAX_CONTROL_COMPARES: usize = 96;
/// Maximum writes in one control transaction.
pub(crate) const MAX_CONTROL_WRITES: usize = 3;

/// The fixed control namespace prefix.
pub(crate) const CONTROL_PREFIX: &[u8] = b"/quervant/v1/control/";
/// The exact D02 meta key (the only permitted external compare key).
pub(crate) const CATALOG_META_KEY: &[u8] = b"/quervant/v1/catalog/meta";

/// The durable term key.
pub(crate) fn term_key() -> Vec<u8> {
    let mut key = CONTROL_PREFIX.to_vec();
    key.extend_from_slice(b"term");
    key
}

/// The durable desired-state key.
pub(crate) fn state_key() -> Vec<u8> {
    let mut key = CONTROL_PREFIX.to_vec();
    key.extend_from_slice(b"state");
    key
}

/// The lease-bound leader key.
pub(crate) fn leader_key() -> Vec<u8> {
    let mut key = CONTROL_PREFIX.to_vec();
    key.extend_from_slice(b"leader");
    key
}

/// The durable per-node epoch key.
pub(crate) fn epoch_key(node: super::types::NodeId) -> Vec<u8> {
    let mut key = CONTROL_PREFIX.to_vec();
    key.extend_from_slice(format!("nodes/{node}/epoch").as_bytes());
    key
}

/// The lease-bound per-node live key.
pub(crate) fn live_key(node: super::types::NodeId) -> Vec<u8> {
    let mut key = CONTROL_PREFIX.to_vec();
    key.extend_from_slice(format!("nodes/{node}/live").as_bytes());
    key
}

fn is_live_key(key: &[u8]) -> bool {
    key.starts_with(b"/quervant/v1/control/nodes/") && key.ends_with(b"/live")
}

fn is_leader_key(key: &[u8]) -> bool {
    key == leader_key()
}

fn in_control_prefix(key: &[u8]) -> bool {
    key.starts_with(CONTROL_PREFIX)
}

/// One control-only compare precondition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ControlCompare {
    VersionEq(Vec<u8>, i64),
    ModRevisionEq(Vec<u8>, i64),
    ValueEq(Vec<u8>, Vec<u8>),
    LeaseEq(Vec<u8>, i64),
    PrefixVersionZero(Vec<u8>),
}

impl ControlCompare {
    fn key(&self) -> &[u8] {
        match self {
            Self::VersionEq(key, _)
            | Self::ModRevisionEq(key, _)
            | Self::ValueEq(key, _)
            | Self::LeaseEq(key, _)
            | Self::PrefixVersionZero(key) => key,
        }
    }

    fn kind_tag(&self) -> u8 {
        match self {
            Self::VersionEq(..) => 1,
            Self::ModRevisionEq(..) => 2,
            Self::ValueEq(..) => 3,
            Self::LeaseEq(..) => 4,
            Self::PrefixVersionZero(..) => 5,
        }
    }
}

/// One control-only write operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ControlWrite {
    Put {
        key: Vec<u8>,
        value: Vec<u8>,
        lease: Option<i64>,
    },
    DeleteExact(Vec<u8>),
}

impl ControlWrite {
    fn key(&self) -> &[u8] {
        match self {
            Self::Put { key, .. } | Self::DeleteExact(key) => key,
        }
    }
}

/// An atomic control transaction with an empty failure branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ControlTxn {
    pub(crate) compares: Vec<ControlCompare>,
    pub(crate) writes: Vec<ControlWrite>,
}

impl ControlTxn {
    /// Validate the structural/security bounds before any backend call.
    pub(crate) fn validate(&self) -> ControlResult<()> {
        if self.compares.is_empty()
            || self.compares.len() > MAX_CONTROL_COMPARES
            || self.writes.is_empty()
            || self.writes.len() > MAX_CONTROL_WRITES
        {
            return Err(ControlError::CorruptMetadata);
        }
        let mut total = 0usize;
        let mut seen: Vec<(u8, Vec<u8>)> = Vec::with_capacity(self.compares.len());
        for compare in &self.compares {
            let key = compare.key();
            if key.is_empty() || key.len() > MAX_KEY_BYTES {
                return Err(ControlError::CorruptMetadata);
            }
            total = total
                .checked_add(key.len())
                .ok_or(ControlError::CorruptMetadata)?;
            match compare {
                ControlCompare::VersionEq(_, expected) => {
                    if *expected < 0 {
                        return Err(ControlError::CorruptMetadata);
                    }
                    if key != CATALOG_META_KEY && !in_control_prefix(key) {
                        return Err(ControlError::CorruptMetadata);
                    }
                }
                ControlCompare::ModRevisionEq(_, expected) => {
                    if *expected <= 0 {
                        return Err(ControlError::CorruptMetadata);
                    }
                    if key != CATALOG_META_KEY && !in_control_prefix(key) {
                        return Err(ControlError::CorruptMetadata);
                    }
                }
                ControlCompare::ValueEq(_, value) => {
                    if key != CATALOG_META_KEY && !in_control_prefix(key) {
                        return Err(ControlError::CorruptMetadata);
                    }
                    if value.len() > MAX_VALUE_BYTES {
                        return Err(ControlError::CorruptMetadata);
                    }
                    total = total
                        .checked_add(value.len())
                        .ok_or(ControlError::CorruptMetadata)?;
                }
                ControlCompare::LeaseEq(_, expected) => {
                    if *expected < 0 {
                        return Err(ControlError::CorruptMetadata);
                    }
                    if !in_control_prefix(key) {
                        return Err(ControlError::CorruptMetadata);
                    }
                }
                ControlCompare::PrefixVersionZero(prefix) => {
                    if prefix.as_slice() != CONTROL_PREFIX {
                        return Err(ControlError::CorruptMetadata);
                    }
                }
            }
            let identity = (compare.kind_tag(), key.to_vec());
            if seen.contains(&identity) {
                return Err(ControlError::CorruptMetadata);
            }
            seen.push(identity);
        }
        let mut written: Vec<Vec<u8>> = Vec::with_capacity(self.writes.len());
        for write in &self.writes {
            let key = write.key();
            if key.is_empty() || key.len() > MAX_KEY_BYTES || !in_control_prefix(key) {
                return Err(ControlError::CorruptMetadata);
            }
            if written.iter().any(|existing| existing == key) {
                return Err(ControlError::CorruptMetadata);
            }
            written.push(key.to_vec());
            total = total
                .checked_add(key.len())
                .ok_or(ControlError::CorruptMetadata)?;
            match write {
                ControlWrite::Put { value, lease, .. } => {
                    if value.len() > MAX_VALUE_BYTES {
                        return Err(ControlError::CorruptMetadata);
                    }
                    total = total
                        .checked_add(value.len())
                        .ok_or(ControlError::CorruptMetadata)?;
                    if let Some(lease) = lease {
                        // Only the exact leader or a node live key may be leased.
                        if *lease <= 0 || !(is_leader_key(key) || is_live_key(key)) {
                            return Err(ControlError::CorruptMetadata);
                        }
                    }
                }
                ControlWrite::DeleteExact(_) => {}
            }
        }
        if total > MAX_TXN_BYTES {
            return Err(ControlError::CorruptMetadata);
        }
        Ok(())
    }
}

/// A verified-only lease grant/renewal result (backend-internal).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LeaseReply {
    pub(crate) native: u64,
    pub(crate) member: u64,
    pub(crate) revision: i64,
    pub(crate) id: i64,
    pub(crate) ttl: i64,
}

/// The control-plane backend: the D02 read seam plus control transactions and
/// lease grant/renewal. No public implementation or spec builder is exposed.
pub(crate) trait ControlBackend: Kv + Send {
    fn control_txn<'a>(
        &'a mut self,
        spec: ControlTxn,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>;

    fn grant_lease<'a>(
        &'a mut self,
        ttl: i64,
    ) -> Pin<Box<dyn Future<Output = ControlResult<LeaseReply>> + Send + 'a>>;

    fn renew_lease<'a>(
        &'a mut self,
        id: i64,
    ) -> Pin<Box<dyn Future<Output = ControlResult<LeaseReply>> + Send + 'a>>;
}

/// The private connector producing one owned backend per operation.
pub(crate) trait Connector: Send + Sync {
    type Backend: ControlBackend;

    fn endpoint_count(&self) -> usize;

    fn cluster_id(&self) -> crate::catalog::ClusterId;

    fn native(&self) -> u64;

    fn connect<'a>(
        &'a self,
        index: usize,
        deadline: tokio::time::Instant,
    ) -> Pin<Box<dyn Future<Output = ControlResult<Self::Backend>> + Send + 'a>>;
}

/// Strict absolute-deadline await for an arbitrary future (plan §4.3).
///
/// Checks before polling, uses `timeout_at`, and rejects a ready-at-or-after
/// result even when the inner future had already completed.
pub(crate) async fn await_before<F, T>(
    deadline: tokio::time::Instant,
    future: F,
) -> ControlResult<T>
where
    F: Future<Output = T>,
{
    if tokio::time::Instant::now() >= deadline {
        return Err(ControlError::Deadline);
    }
    match tokio::time::timeout_at(deadline, future).await {
        Err(_elapsed) => Err(ControlError::Deadline),
        Ok(value) => {
            if tokio::time::Instant::now() >= deadline {
                return Err(ControlError::Deadline);
            }
            Ok(value)
        }
    }
}

/// Absolute-deadline check before observing/publishing a result.
pub(crate) fn check_deadline(deadline: tokio::time::Instant) -> ControlResult<()> {
    if tokio::time::Instant::now() >= deadline {
        Err(ControlError::Deadline)
    } else {
        Ok(())
    }
}

/// Map a sanitized D02 backend failure to a control failure.
pub(crate) fn map_range_failure(failure: KvFailure) -> ControlError {
    match failure {
        KvFailure::Deadline => ControlError::Deadline,
        KvFailure::Unavailable => ControlError::Unavailable,
        KvFailure::PermissionDenied => ControlError::PermissionDenied,
        KvFailure::Compacted => ControlError::SnapshotExpired,
        KvFailure::InvalidResponse => ControlError::Unavailable,
    }
}

// ---------------------------------------------------------------------------
// Read-only forwarding of the D02 Kv seam.
// ---------------------------------------------------------------------------

impl<T: Kv + ?Sized> Kv for &mut T {
    fn range<'a>(
        &'a mut self,
        spec: RangeSpec,
    ) -> Pin<Box<dyn Future<Output = Result<RangeReply, KvFailure>> + Send + 'a>> {
        (**self).range(spec)
    }

    fn txn<'a>(
        &'a mut self,
        _spec: TxnSpec,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>> {
        // The D02 transaction path is prohibited inside the read-only bridge.
        Box::pin(async { Err(KvFailure::InvalidResponse) })
    }
}
