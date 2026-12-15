//! One node-wide bounded data-store admission for admitted local operations.
//!
//! The gate is built once from the validated D05-B node share. It owns only two
//! runtime bounds:
//!
//! * one semaphore with exactly the configured in-flight call count; every
//!   `put`, `get`, `head` and `delete` call holds one permit from actual
//!   provider dispatch to actual settlement;
//! * one integer GET token bucket that starts empty, refills at the configured
//!   MiB/s, and is capped at the fixed 64 MiB burst.
//!
//! Every invocation acquires an owned [`CallGuard`] before it waits for credit,
//! a provider permit or provider I/O. The guard counts a predispatch waiter
//! until the logical dispatch point, then a dispatched call until the provider
//! future actually returns. Release eligibility requires both counts to be zero.
//! A guard dropped before dispatch donates nothing and calls no provider; a
//! guard dropped after dispatch leaves the provider outcome unknown, retains its
//! operation charge and provider permit, and quarantines node admission.
//!
//! A GET charges `TransferLimits::max_bytes` *before* dispatch, so a caller
//! cannot amplify work with ranges or retries. Tokens are never refunded after
//! dispatch, and this wrapper performs no retry of its own. Every scope was
//! issued with an absolute deadline bounded by the operation's phase boundary
//! and the observed lease. Call admission and final dispatch also recheck the
//! current drain boundary under the owner lock for every method. Waits are
//! bounded by cancellation and the absolute scope deadline. No lock is held
//! across sleep or provider I/O. A predispatch waiter holds no provider permit
//! while it sleeps for GET credit.

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use quervant_objectstore::{
    ByteRange, ContentDescriptor, ObjectKey, ObjectMetadata, ObjectStore, ObjectStoreCapabilities,
    ObjectStoreError, PutOutcome, PutPrecondition, TransferLimits,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::{LocalError, LocalOperationId, OwnerInner};
use crate::capacity::NodeShare;

/// Maximum bytes one wrapped GET may request, matching the fixed node burst.
pub(crate) const MAX_GET_BYTES: u64 = 64 * 1024 * 1024;

/// Token budget units per byte-second (one byte of credit for one nanosecond).
const NANOS_PER_SECOND: u128 = 1_000_000_000;
/// Token budget units in one MiB of burst capacity.
const UNITS_PER_MIB: u128 = 1024 * 1024 * NANOS_PER_SECOND;

/// A call has registered but no provider request has been made.
const CALL_WAITING: u8 = 0;
/// The logical dispatch point has passed; the provider outcome is unknown until
/// the future returns or is dropped.
const CALL_DISPATCHED: u8 = 1;
/// The provider future returned and the guard's ownership is settled.
const CALL_SETTLED: u8 = 2;

/// The node-wide in-flight call and GET byte budget.
#[derive(Debug)]
pub(crate) struct StoreGate {
    share: NodeShare,
    permits: Arc<Semaphore>,
    budget: Mutex<GetBudget>,
    /// Test-only pending skew that the final commit's credit-lock acquisition
    /// applies, standing for time consumed while waiting for that lock.
    #[cfg(test)]
    commit_clock_offset: Mutex<Option<Duration>>,
    /// The live test-only skew read by the final commit's time sample.
    #[cfg(test)]
    commit_clock_skew: Mutex<Duration>,
    /// How many final GET commits sampled their monotone time (test only).
    #[cfg(test)]
    commit_samples: std::sync::atomic::AtomicU32,
    #[cfg(test)]
    credit_wait_hook: Mutex<Option<CreditWaitHook>>,
}

#[cfg(test)]
#[derive(Debug)]
pub(crate) struct CreditWaitHook {
    pub(crate) before_lock: tokio::sync::oneshot::Sender<()>,
    pub(crate) resume: tokio::sync::oneshot::Receiver<()>,
    pub(crate) after_wait: tokio::sync::oneshot::Sender<()>,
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
            #[cfg(test)]
            commit_clock_offset: Mutex::new(None),
            #[cfg(test)]
            commit_clock_skew: Mutex::new(Duration::ZERO),
            #[cfg(test)]
            commit_samples: std::sync::atomic::AtomicU32::new(0),
            #[cfg(test)]
            credit_wait_hook: Mutex::new(None),
        }
    }

    #[cfg(test)]
    pub(crate) fn set_credit_wait_hook(&self, hook: CreditWaitHook) {
        *self.credit_wait_hook.lock().expect("credit hook lock") = Some(hook);
    }

    /// The configured node share this gate enforces.
    pub(crate) fn share(&self) -> NodeShare {
        self.share
    }

    /// The provider-call permits that are neither held nor permanently
    /// retained by an uncertain dispatched call.
    #[cfg(test)]
    pub(crate) fn available_provider_calls(&self) -> usize {
        self.permits.available_permits()
    }

    /// The current retained GET credit units (no refill is performed).
    #[cfg(test)]
    pub(crate) fn get_credit_units(&self) -> u128 {
        self.budget().units
    }

    /// Recheck and debit GET credit with an already-sampled monotone time.
    ///
    /// The fixed owner-then-bucket lock order is preserved: this function holds
    /// and acquires no owner state and never calls back into the owner. `false`
    /// leaves every token untouched so the caller can resume its finite credit
    /// wait.
    pub(super) fn try_debit(budget: &mut GetBudget, now: Instant, bytes: u64) -> bool {
        budget.refill(now);
        let required = GetBudget::required_units(bytes);
        if budget.units >= required {
            budget.units -= required;
            true
        } else {
            false
        }
    }

    /// The GET-credit lock. The fixed owner-then-bucket order means the caller
    /// already holds the owner lock when this is acquired for a final commit.
    pub(super) fn budget(&self) -> std::sync::MutexGuard<'_, GetBudget> {
        self.budget.lock().expect("local get budget lock")
    }

    /// Acquire the GET-credit lock for the final logical dispatch commit.
    ///
    /// The caller already holds the owner lock, so the fixed owner-then-bucket
    /// order is preserved. The deadline and liveness decision is sampled only
    /// after this returns, so a contended credit lock can never let an expired
    /// scope debit credit or reach a provider. No lock is held across provider
    /// I/O.
    pub(super) fn commit_budget(&self) -> std::sync::MutexGuard<'_, GetBudget> {
        let budget = self.budget();
        #[cfg(test)]
        {
            let pending = self
                .commit_clock_offset
                .lock()
                .expect("local commit clock lock")
                .take();
            if let Some(pending) = pending {
                *self
                    .commit_clock_skew
                    .lock()
                    .expect("local commit skew lock") = pending;
            }
        }
        budget
    }

    /// The monotone time used for the final logical dispatch commitment.
    ///
    /// Production reads the runtime clock after both locks are held; the test
    /// seam adds the skew a simulated contended credit wait consumed.
    pub(super) fn commit_now(&self) -> Instant {
        let now = Instant::now();
        #[cfg(test)]
        {
            self.commit_samples.fetch_add(1, Ordering::SeqCst);
            let skew = *self
                .commit_clock_skew
                .lock()
                .expect("local commit skew lock");
            if !skew.is_zero() {
                return now + skew;
            }
        }
        now
    }

    /// Inject one-shot time consumption at the final GET credit-lock boundary.
    #[cfg(test)]
    pub(crate) fn set_commit_clock_offset(&self, offset: Option<Duration>) {
        *self
            .commit_clock_offset
            .lock()
            .expect("local commit clock lock") = offset;
    }

    /// How many final GET commits sampled their monotone time (test only).
    #[cfg(test)]
    pub(crate) fn commit_samples(&self) -> u32 {
        self.commit_samples.load(Ordering::SeqCst)
    }
}

/// The integer GET token bucket.
///
/// It is visible to the parent module so the final combined GET commit can
/// sample time and debit while the owner lock is already held.
#[derive(Debug)]
pub(super) struct GetBudget {
    units: u128,
    capacity_units: u128,
    /// Bytes of credit granted per elapsed second.
    rate_bytes_per_second: u128,
    last: Instant,
}

impl GetBudget {
    /// Refill for the monotone elapsed interval and cap at the burst.
    fn refill(&mut self, now: Instant) {
        if now <= self.last {
            return;
        }
        let elapsed = now.duration_since(self.last);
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

/// One owned data-store call attempt.
///
/// The guard is created by [`OwnerInner::begin_call`] before any wrapper wait
/// and is dropped by the wrapper future. Scope clones hold no guard, so only an
/// actually invoked call retains its operation's release eligibility.
pub(super) struct CallGuard {
    owner: Arc<OwnerInner>,
    id: LocalOperationId,
    state: AtomicU8,
    permit: Option<OwnedSemaphorePermit>,
}

impl CallGuard {
    pub(super) fn waiting(owner: Arc<OwnerInner>, id: LocalOperationId) -> Self {
        Self {
            owner,
            id,
            state: AtomicU8::new(CALL_WAITING),
            permit: None,
        }
    }

    /// Retain the shared provider permit until this call settles.
    fn set_permit(&mut self, permit: OwnedSemaphorePermit) {
        self.permit = Some(permit);
    }

    /// Cross the logical dispatch point after the owner revalidated the exact
    /// owner, operation liveness, current drain boundary and scope deadline.
    fn dispatch(&mut self, deadline: Instant) -> Result<(), ObjectStoreError> {
        self.owner.dispatch_call(self.id, deadline)?;
        self.state.store(CALL_DISPATCHED, Ordering::Release);
        Ok(())
    }

    /// Cross the combined GET dispatch point. `Ok(false)` means another GET
    /// consumed the observed credit; the caller releases its permit and resumes
    /// the finite credit wait with no provider call and no debit.
    fn dispatch_get(&mut self, deadline: Instant, bytes: u64) -> Result<bool, ObjectStoreError> {
        if !self.owner.dispatch_get(self.id, deadline, bytes)? {
            return Ok(false);
        }
        self.state.store(CALL_DISPATCHED, Ordering::Release);
        Ok(true)
    }

    /// Mark the provider call settled, donate its permit and drive only this
    /// operation's eligible release.
    fn finish(&mut self) {
        self.state.store(CALL_SETTLED, Ordering::Release);
        // A settled call donates its provider capacity normally.
        self.permit.take();
        self.owner.finish_call(self.id);
    }
}

impl fmt::Debug for CallGuard {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CallGuard")
            .field("id", &self.id)
            .field("state", &self.state.load(Ordering::Acquire))
            .finish()
    }
}

impl Drop for CallGuard {
    fn drop(&mut self) {
        match self.state.load(Ordering::Acquire) {
            // A call dropped before dispatch performed no provider work.
            CALL_WAITING => self.owner.abandon_wait(self.id),
            CALL_DISPATCHED => {
                // Provider settlement is unknown. Never donate its capacity:
                // forget the permit so the slot cannot be reused while the
                // operation holds an unresolved charge.
                if let Some(permit) = self.permit.take() {
                    permit.forget();
                }
                self.owner.uncertain_call(self.id);
            }
            _ => {}
        }
    }
}

/// One immutable snapshot of an operation's live scope bounds.
///
/// A writer-opening scope may be renewed by a fresh B2 acquisition; every
/// provider call snapshots these fields once at invocation and never observes
/// a renewal that arrives after its own dispatch.
#[derive(Clone, Debug)]
pub(super) struct ScopeSnapshot {
    cancel: CancellationToken,
    live: Arc<AtomicBool>,
    deadline: Instant,
}

impl ScopeSnapshot {
    fn check_admitted(&self, owner: &OwnerInner, now: Instant) -> Result<(), ObjectStoreError> {
        if !owner.is_alive() || !self.live.load(Ordering::Acquire) || self.cancel.is_cancelled() {
            return Err(ObjectStoreError::Cancelled);
        }
        if now >= self.deadline {
            return Err(ObjectStoreError::Timeout);
        }
        Ok(())
    }
}

/// The private renewal handle of one opening-issued store scope.
///
/// It is only mutable through [`LocalOwner`]'s fresh acquisition path; holding
/// this value grants no authority to extend an expired or cancelled scope.
#[derive(Clone)]
pub(crate) struct ScopeRenewal {
    id: LocalOperationId,
    cell: Arc<Mutex<ScopeSnapshot>>,
}

impl ScopeRenewal {
    /// The exact operation identity this scope belongs to.
    pub(crate) const fn id(&self) -> LocalOperationId {
        self.id
    }

    /// The current snapshotted absolute deadline.
    pub(crate) fn deadline(&self) -> Instant {
        self.cell.lock().expect("scope renewal lock").deadline
    }

    /// The current cooperative cancellation token.
    pub(crate) fn cancellation(&self) -> CancellationToken {
        self.cell.lock().expect("scope renewal lock").cancel.clone()
    }

    /// Replace the shared snapshot only for the exact operation, assignment
    /// and incarnation that own this renewal handle.
    pub(super) fn renew(
        &self,
        id: LocalOperationId,
        assignment: super::Assignment,
        incarnation: super::Incarnation,
        deadline: Instant,
        cancel: CancellationToken,
        live: Arc<AtomicBool>,
    ) -> Result<(), LocalError> {
        if self.id != id || id.assignment() != assignment || assignment.incarnation() != incarnation
        {
            return Err(LocalError::Stale(id));
        }
        *self.cell.lock().expect("scope renewal lock") = ScopeSnapshot {
            cancel,
            live,
            deadline,
        };
        Ok(())
    }
}

/// The admission context of one already admitted local operation.
///
/// The scope is only constructed by [`super::LocalOwner::store_scope`] or by the
/// admitted opening scope, so a data-store call cannot be made without an owned
/// operation record, its cooperative cancellation token, its live admission flag
/// and its bounded deadline. The value carries no credential and grants no
/// authority beyond the operation that produced it.
#[derive(Clone)]
pub(crate) struct StoreScope {
    owner: Arc<OwnerInner>,
    id: LocalOperationId,
    gate: Arc<StoreGate>,
    cancel: CancellationToken,
    live: Arc<AtomicBool>,
    deadline: Instant,
}

impl fmt::Debug for StoreScope {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StoreScope")
            .field("id", &self.id)
            .field("deadline", &self.deadline)
            .finish()
    }
}

impl StoreScope {
    pub(super) fn new(
        owner: Arc<OwnerInner>,
        id: LocalOperationId,
        gate: Arc<StoreGate>,
        cancel: CancellationToken,
        live: Arc<AtomicBool>,
        deadline: Instant,
    ) -> Self {
        Self {
            owner,
            id,
            gate,
            cancel,
            live,
            deadline,
        }
    }

    /// The absolute deadline this scope was issued with.
    pub(crate) fn deadline(&self) -> Instant {
        self.deadline
    }

    /// The cooperative cancellation token captured for this scope.
    pub(crate) fn cancellation(&self) -> CancellationToken {
        self.cancel.clone()
    }

    /// Wrap `inner` with this operation's bounded admission.
    pub(crate) fn wrap<S: ObjectStore>(&self, inner: Arc<S>) -> ScopedObjectStore<S> {
        ScopedObjectStore {
            inner,
            owner: Arc::clone(&self.owner),
            id: self.id,
            gate: Arc::clone(&self.gate),
            scope: Arc::new(Mutex::new(ScopeSnapshot {
                cancel: self.cancel.clone(),
                live: Arc::clone(&self.live),
                deadline: self.deadline,
            })),
        }
    }

    /// Wrap `inner` with a renewable same-operation scope and its private
    /// renewal handle. Only an owner fresh acquisition can update the handle.
    pub(crate) fn wrap_renewable<S: ObjectStore>(
        &self,
        inner: Arc<S>,
    ) -> (ScopedObjectStore<S>, ScopeRenewal) {
        let cell = Arc::new(Mutex::new(ScopeSnapshot {
            cancel: self.cancel.clone(),
            live: Arc::clone(&self.live),
            deadline: self.deadline,
        }));
        let scoped = ScopedObjectStore {
            inner,
            owner: Arc::clone(&self.owner),
            id: self.id,
            gate: Arc::clone(&self.gate),
            scope: Arc::clone(&cell),
        };
        (scoped, ScopeRenewal { id: self.id, cell })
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
    owner: Arc<OwnerInner>,
    id: LocalOperationId,
    gate: Arc<StoreGate>,
    scope: Arc<Mutex<ScopeSnapshot>>,
}

impl<S: ObjectStore> ScopedObjectStore<S> {
    /// Snapshot the current renewed scope once for one provider invocation.
    fn snapshot(&self) -> ScopeSnapshot {
        self.scope.lock().expect("scope snapshot lock").clone()
    }

    fn check_admitted(
        &self,
        snapshot: &ScopeSnapshot,
        now: Instant,
    ) -> Result<(), ObjectStoreError> {
        snapshot.check_admitted(&self.owner, now)
    }

    /// Acquire the shared in-flight permit, bounded by cancellation/deadline.
    async fn permit(
        &self,
        snapshot: &ScopeSnapshot,
    ) -> Result<OwnedSemaphorePermit, ObjectStoreError> {
        self.check_admitted(snapshot, Instant::now())?;
        let acquire = Arc::clone(&self.gate.permits).acquire_owned();
        tokio::pin!(acquire);
        tokio::select! {
            biased;
            _ = snapshot.cancel.cancelled() => Err(ObjectStoreError::Cancelled),
            outcome = tokio::time::timeout_at(snapshot.deadline, acquire) => match outcome {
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

    /// Wait until the GET bucket could cover the request, without a provider
    /// permit and without debiting. The bucket lock is released before sleep.
    async fn wait_for_get_credit(
        &self,
        snapshot: &ScopeSnapshot,
        limits: &TransferLimits,
    ) -> Result<(), ObjectStoreError> {
        let bytes = limits.max_bytes;
        let required = GetBudget::required_units(bytes);
        loop {
            let wait = {
                self.check_admitted(snapshot, Instant::now())?;
                #[cfg(test)]
                let hook = self
                    .gate
                    .credit_wait_hook
                    .lock()
                    .expect("credit hook lock")
                    .take();
                #[cfg(test)]
                let after_wait = if let Some(hook) = hook {
                    let _ = hook.before_lock.send(());
                    let _ = hook.resume.await;
                    Some(hook.after_wait)
                } else {
                    None
                };
                let mut budget = self.gate.budget();
                let now = Instant::now();
                self.check_admitted(snapshot, now)?;
                budget.refill(now);
                let wait = if budget.units >= required {
                    None
                } else {
                    Some(budget.wait_for(bytes))
                };
                #[cfg(test)]
                if let Some(after_wait) = after_wait {
                    let _ = after_wait.send(());
                }
                if let Some(wait) = wait {
                    wait
                } else {
                    return Ok(());
                }
            };
            tokio::select! {
                biased;
                _ = snapshot.cancel.cancelled() => return Err(ObjectStoreError::Cancelled),
                _ = tokio::time::sleep_until(snapshot.deadline) => {
                    return Err(ObjectStoreError::Timeout);
                }
                _ = tokio::time::sleep(wait) => {}
            }
        }
    }

    fn after_dispatch<T>(
        &self,
        snapshot: &ScopeSnapshot,
        result: Result<T, ObjectStoreError>,
    ) -> Result<T, ObjectStoreError> {
        match result {
            // An inner typed failure is passed through unchanged; consumed
            // tokens and the held permit are not refunded.
            Err(error) => Err(error),
            Ok(value) => self
                .check_admitted(snapshot, Instant::now())
                .map(|()| value),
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
        let snapshot = self.snapshot();
        let mut call = self.owner.begin_call(self.id, snapshot.deadline)?;
        let permit = self.permit(&snapshot).await?;
        self.check_admitted(&snapshot, Instant::now())?;
        call.set_permit(permit);
        call.dispatch(snapshot.deadline)?;
        let outcome = self
            .inner
            .put(key, expected, body, precondition, limits)
            .await;
        // The permit is retained until the inner future has settled.
        call.finish();
        self.after_dispatch(&snapshot, outcome)
    }

    async fn get(
        &self,
        key: &ObjectKey,
        range: Option<ByteRange>,
        limits: &TransferLimits,
    ) -> Result<Vec<u8>, ObjectStoreError> {
        self.validate_get(limits)?;
        let snapshot = self.snapshot();
        let mut call = self.owner.begin_call(self.id, snapshot.deadline)?;
        loop {
            // A credit waiter holds no provider permit, so unrelated HEAD, PUT
            // and DELETE calls keep using the configured provider capacity.
            self.wait_for_get_credit(&snapshot, limits).await?;
            let permit = self.permit(&snapshot).await?;
            match call.dispatch_get(snapshot.deadline, limits.max_bytes)? {
                true => {
                    call.set_permit(permit);
                    let bytes = self.inner.get(key, range, limits).await;
                    // The permit and the consumed tokens are retained until the
                    // inner future has settled.
                    call.finish();
                    return self.after_dispatch(&snapshot, bytes);
                }
                // Another GET took the observed credit; release the permit and
                // resume the finite, deadline-bounded credit wait.
                false => drop(permit),
            }
        }
    }

    async fn head(&self, key: &ObjectKey) -> Result<ObjectMetadata, ObjectStoreError> {
        let snapshot = self.snapshot();
        let mut call = self.owner.begin_call(self.id, snapshot.deadline)?;
        let permit = self.permit(&snapshot).await?;
        self.check_admitted(&snapshot, Instant::now())?;
        call.set_permit(permit);
        call.dispatch(snapshot.deadline)?;
        let metadata = self.inner.head(key).await;
        call.finish();
        self.after_dispatch(&snapshot, metadata)
    }

    async fn delete(&self, key: &ObjectKey) -> Result<(), ObjectStoreError> {
        let snapshot = self.snapshot();
        let mut call = self.owner.begin_call(self.id, snapshot.deadline)?;
        let permit = self.permit(&snapshot).await?;
        self.check_admitted(&snapshot, Instant::now())?;
        call.set_permit(permit);
        call.dispatch(snapshot.deadline)?;
        let outcome = self.inner.delete(key).await;
        call.finish();
        self.after_dispatch(&snapshot, outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::{GetBudget, NANOS_PER_SECOND};
    use std::time::Duration;
    use tokio::time::Instant;

    #[test]
    fn backward_refill_sample_preserves_timestamp_and_credit() {
        let start = Instant::now();
        let mut budget = GetBudget {
            units: 0,
            capacity_units: 4 * NANOS_PER_SECOND,
            rate_bytes_per_second: 1,
            last: start,
        };
        budget.refill(start + Duration::from_secs(2));
        assert_eq!(budget.units, 2 * NANOS_PER_SECOND);
        budget.units = 0;
        budget.refill(start + Duration::from_secs(1));
        assert_eq!(budget.last, start + Duration::from_secs(2));
        assert_eq!(budget.units, 0);
        budget.refill(start + Duration::from_secs(3));
        assert_eq!(budget.units, NANOS_PER_SECOND);
    }
}
