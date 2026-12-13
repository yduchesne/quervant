//! One node-wide bounded data-store admission for admitted local operations.
//!
//! The gate is built once from the validated D05-B node share. It owns only two
//! runtime bounds:
//!
//! * one semaphore with exactly the configured in-flight call count; every
//!   `put`, `get`, `head` and `delete` call holds one permit from dispatch to
//!   actual settlement;
//! * one integer GET token bucket that starts empty, refills at the configured
//!   MiB/s, and is capped at the fixed 64 MiB burst.
//!
//! A GET charges `TransferLimits::max_bytes` *before* dispatch, so a caller
//! cannot amplify work with ranges or retries. Tokens are never refunded after
//! dispatch, and this wrapper performs no retry of its own. Waits are bounded by
//! the operation's cancellation and absolute deadline and never hold a lock
//! across sleep or provider I/O.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use quervant_objectstore::{
    ByteRange, ContentDescriptor, ObjectKey, ObjectMetadata, ObjectStore, ObjectStoreCapabilities,
    ObjectStoreError, PutOutcome, PutPrecondition, TransferLimits,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::capacity::NodeShare;

/// Maximum bytes one wrapped GET may request, matching the fixed node burst.
pub(crate) const MAX_GET_BYTES: u64 = 64 * 1024 * 1024;

/// Token budget units per byte-second (one byte of credit for one nanosecond).
const NANOS_PER_SECOND: u128 = 1_000_000_000;
/// Token budget units in one MiB of burst capacity.
const UNITS_PER_MIB: u128 = 1024 * 1024 * NANOS_PER_SECOND;

/// The node-wide in-flight call and GET byte budget.
#[derive(Debug)]
pub(crate) struct StoreGate {
    share: NodeShare,
    permits: Arc<Semaphore>,
    budget: Mutex<GetBudget>,
}

impl StoreGate {
    /// Build the node-wide gate from one validated share.
    ///
    /// The GET bucket starts empty, so the first GET observes no donated credit.
    pub(crate) fn new(share: NodeShare) -> Self {
        let rate_bytes_per_second = u128::from(share.get_rate_mib_s()).saturating_mul(1024 * 1024);
        let capacity_units = u128::from(share.get_burst_mib()).saturating_mul(UNITS_PER_MIB);
        Self {
            share,
            permits: Arc::new(Semaphore::new(
                usize::try_from(share.in_flight_calls()).unwrap_or(usize::MAX),
            )),
            budget: Mutex::new(GetBudget {
                units: 0,
                capacity_units,
                rate_bytes_per_second,
                last: Instant::now(),
            }),
        }
    }

    /// The configured node share this gate enforces.
    pub(crate) fn share(&self) -> NodeShare {
        self.share
    }

    fn budget(&self) -> std::sync::MutexGuard<'_, GetBudget> {
        self.budget.lock().expect("local get budget lock")
    }
}

/// The integer GET token bucket.
#[derive(Debug)]
struct GetBudget {
    units: u128,
    capacity_units: u128,
    /// Bytes of credit granted per elapsed second.
    rate_bytes_per_second: u128,
    last: Instant,
}

impl GetBudget {
    /// Refill for the monotone elapsed interval and cap at the burst.
    fn refill(&mut self, now: Instant) {
        let elapsed = now.saturating_duration_since(self.last);
        self.last = now;
        let gain = elapsed
            .as_nanos()
            .saturating_mul(self.rate_bytes_per_second);
        self.units = self.units.saturating_add(gain).min(self.capacity_units);
    }

    /// The credit units one request consumes.
    fn required_units(bytes: u64) -> u128 {
        u128::from(bytes).saturating_mul(NANOS_PER_SECOND)
    }

    /// The finite refill interval still needed for a request.
    fn wait_for(&self, bytes: u64) -> Duration {
        let missing = Self::required_units(bytes).saturating_sub(self.units);
        // At least one nanosecond so a paused clock cannot spin on a zero wait.
        let nanos = missing.div_ceil(self.rate_bytes_per_second).max(1);
        Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
    }
}

/// The admission context of one already admitted local operation.
///
/// The scope is only constructed by [`super::LocalOwner::store_scope`], so a
/// data-store call cannot be made without an owned operation record, its
/// cooperative cancellation token, its live admission flag and its bounded
/// deadline. The value carries no credential and grants no authority beyond the
/// operation that produced it.
#[derive(Clone, Debug)]
pub(crate) struct StoreScope {
    gate: Arc<StoreGate>,
    cancel: CancellationToken,
    live: Arc<AtomicBool>,
    deadline: Instant,
}

impl StoreScope {
    pub(crate) fn new(
        gate: Arc<StoreGate>,
        cancel: CancellationToken,
        live: Arc<AtomicBool>,
        deadline: Instant,
    ) -> Self {
        Self {
            gate,
            cancel,
            live,
            deadline,
        }
    }

    /// Wrap `inner` with this operation's bounded admission.
    pub(crate) fn wrap<S: ObjectStore>(&self, inner: Arc<S>) -> ScopedObjectStore<S> {
        ScopedObjectStore {
            inner,
            gate: Arc::clone(&self.gate),
            cancel: self.cancel.clone(),
            live: Arc::clone(&self.live),
            deadline: self.deadline,
        }
    }
}

/// A provider-preserving [`ObjectStore`] view for one admitted operation.
///
/// Capabilities and inner errors are forwarded unchanged. Successful inner
/// results observed after cancellation or the scope deadline are replaced by
/// [`ObjectStoreError::Cancelled`] or [`ObjectStoreError::Timeout`]; the permit
/// and any consumed GET tokens are retained until the inner call settles.
#[derive(Debug)]
pub(crate) struct ScopedObjectStore<S> {
    inner: Arc<S>,
    gate: Arc<StoreGate>,
    cancel: CancellationToken,
    live: Arc<AtomicBool>,
    deadline: Instant,
}

impl<S: ObjectStore> ScopedObjectStore<S> {
    fn check_admitted(&self, now: Instant) -> Result<(), ObjectStoreError> {
        if !self.live.load(Ordering::Acquire) || self.cancel.is_cancelled() {
            return Err(ObjectStoreError::Cancelled);
        }
        if now >= self.deadline {
            return Err(ObjectStoreError::Timeout);
        }
        Ok(())
    }

    /// Acquire the shared in-flight permit, bounded by cancellation/deadline.
    async fn permit(&self) -> Result<OwnedSemaphorePermit, ObjectStoreError> {
        self.check_admitted(Instant::now())?;
        let acquire = Arc::clone(&self.gate.permits).acquire_owned();
        tokio::pin!(acquire);
        tokio::select! {
            biased;
            _ = self.cancel.cancelled() => Err(ObjectStoreError::Cancelled),
            outcome = tokio::time::timeout_at(self.deadline, acquire) => match outcome {
                Ok(Ok(permit)) => Ok(permit),
                Ok(Err(_closed)) => Err(ObjectStoreError::Cancelled),
                Err(_elapsed) => Err(ObjectStoreError::Timeout),
            },
        }
    }

    /// Validate the fixed GET bound before any admission wait or dispatch.
    fn validate_get(&self, limits: &TransferLimits) -> Result<(), ObjectStoreError> {
        let burst = self
            .gate
            .share()
            .get_burst_mib()
            .saturating_mul(1024 * 1024);
        let limit = burst.min(MAX_GET_BYTES);
        if limits.max_bytes > limit {
            return Err(ObjectStoreError::LimitExceeded {
                limit,
                requested: limits.max_bytes,
            });
        }
        Ok(())
    }

    /// Wait for and atomically debit GET credit before provider dispatch.
    ///
    /// The admission flag, cancellation token and deadline are re-checked in
    /// the same critical section as the debit. The bucket lock is released
    /// before every sleep and is never held across provider I/O.
    async fn charge_get(&self, limits: &TransferLimits) -> Result<(), ObjectStoreError> {
        let bytes = limits.max_bytes;
        loop {
            let wait = {
                let now = Instant::now();
                self.check_admitted(now)?;
                let mut budget = self.gate.budget();
                budget.refill(now);
                if !self.live.load(Ordering::Acquire) || self.cancel.is_cancelled() {
                    return Err(ObjectStoreError::Cancelled);
                }
                if now >= self.deadline {
                    return Err(ObjectStoreError::Timeout);
                }
                let required = GetBudget::required_units(bytes);
                if budget.units >= required {
                    budget.units -= required;
                    return Ok(());
                }
                budget.wait_for(bytes)
            };
            tokio::select! {
                biased;
                _ = self.cancel.cancelled() => return Err(ObjectStoreError::Cancelled),
                _ = tokio::time::sleep_until(self.deadline) => {
                    return Err(ObjectStoreError::Timeout);
                }
                _ = tokio::time::sleep(wait) => {}
            }
        }
    }

    fn after_dispatch<T>(
        &self,
        result: Result<T, ObjectStoreError>,
    ) -> Result<T, ObjectStoreError> {
        match result {
            // An inner typed failure is passed through unchanged; consumed
            // tokens and the held permit are not refunded.
            Err(error) => Err(error),
            Ok(value) => self.check_admitted(Instant::now()).map(|()| value),
        }
    }
}

impl<S: ObjectStore> ObjectStore for ScopedObjectStore<S> {
    fn capabilities(&self) -> ObjectStoreCapabilities {
        self.inner.capabilities()
    }

    async fn put(
        &self,
        key: &ObjectKey,
        expected: &ContentDescriptor,
        body: &[u8],
        precondition: PutPrecondition,
        limits: &TransferLimits,
    ) -> Result<PutOutcome, ObjectStoreError> {
        let _permit = self.permit().await?;
        self.check_admitted(Instant::now())?;
        let outcome = self
            .inner
            .put(key, expected, body, precondition, limits)
            .await;
        // The permit is retained until the inner future has settled.
        self.after_dispatch(outcome)
    }

    async fn get(
        &self,
        key: &ObjectKey,
        range: Option<ByteRange>,
        limits: &TransferLimits,
    ) -> Result<Vec<u8>, ObjectStoreError> {
        self.validate_get(limits)?;
        let _permit = self.permit().await?;
        self.charge_get(limits).await?;
        let bytes = self.inner.get(key, range, limits).await;
        self.after_dispatch(bytes)
    }

    async fn head(&self, key: &ObjectKey) -> Result<ObjectMetadata, ObjectStoreError> {
        let _permit = self.permit().await?;
        self.check_admitted(Instant::now())?;
        let metadata = self.inner.head(key).await;
        self.after_dispatch(metadata)
    }

    async fn delete(&self, key: &ObjectKey) -> Result<(), ObjectStoreError> {
        let _permit = self.permit().await?;
        self.check_admitted(Instant::now())?;
        let outcome = self.inner.delete(key).await;
        self.after_dispatch(outcome)
    }
}
