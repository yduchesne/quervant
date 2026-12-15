//! Transport-neutral D05-G lifecycle observation contract.
//!
//! One request names the exact logical/native cluster and complete local
//! assignment identity, optionally bound to one expected local operation
//! generation. One result is closed: reader Empty/Committed, writer
//! Empty/Committed, exact settled physical release, or unavailable. Positive
//! results carry the complete typed installed identity; Available and Released
//! prove no readiness. Nothing in this module performs I/O, mutates an owner or
//! holds a lock across network work.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use quervant_objectstore::ObjectStore;

use crate::catalog::{ClusterId, RoutingTopology, SchemaVersion};
use crate::local::{LocalOperationId, ReaderLifecycle, WriterLifecycle};
use crate::publication::{CommittedGeneration, InstalledOwner, WriterGrant};

use super::placement::{SlotBinding, SlotProbeRequest, SlotProbeResult, SlotTarget};
use super::types::{Assignment, AssignmentRole, ControlError, ControlResult, Incarnation, NodeId};

/// One bounded read-only lifecycle observation request.
///
/// Both reader and writer assignments are admitted. The request carries the
/// logical cluster derived from the assignment, the nonzero native cluster
/// identity and, when already observed, the exact expected local operation
/// identity (which itself embeds the same assignment and a nonzero generation).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct LifecycleRequest {
    pub(crate) cluster: ClusterId,
    pub(crate) native: u64,
    pub(crate) assignment: Assignment,
    pub(crate) operation: Option<LocalOperationId>,
}

impl LifecycleRequest {
    /// Build and validate one lifecycle request before any dispatch.
    ///
    /// # Errors
    ///
    /// Returns [`ControlError::InvalidInput`] for a zero native identity or an
    /// expected operation that belongs to another assignment or generation.
    pub(crate) fn new(
        native: u64,
        assignment: Assignment,
        operation: Option<LocalOperationId>,
    ) -> ControlResult<Self> {
        if native == 0 {
            return Err(ControlError::InvalidInput);
        }
        let cluster = assignment.shard().cluster();
        if let Some(expected) = operation
            && (expected.assignment() != assignment || expected.generation() == 0)
        {
            return Err(ControlError::InvalidInput);
        }
        Ok(Self {
            cluster,
            native,
            assignment,
            operation,
        })
    }

    /// Validate an explicitly carried cluster/native pair before dispatch.
    ///
    /// # Errors
    ///
    /// Returns [`ControlError::InvalidInput`] when the logical cluster differs
    /// from the assignment, the native identity is zero, or the expected local
    /// operation does not bind this exact assignment.
    pub(crate) fn with_cluster(
        cluster: ClusterId,
        native: u64,
        assignment: Assignment,
        operation: Option<LocalOperationId>,
    ) -> ControlResult<Self> {
        let request = Self::new(native, assignment, operation)?;
        if request.cluster != cluster {
            return Err(ControlError::InvalidInput);
        }
        Ok(request)
    }

    /// The exact expected local operation generation, when supplied.
    #[allow(dead_code)]
    #[must_use]
    pub(crate) fn expected_generation(&self) -> Option<u64> {
        self.operation.map(LocalOperationId::generation)
    }
}

/// One positive installed writer binding.
///
/// It carries the exact installed grant, installed owner and effective verified
/// base. It is constructed only from a currently active installed writer cell;
/// a status diagnostic target, pending publication or historical target can
/// never produce this value.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct WriterSlotBinding {
    pub(crate) assignment: Assignment,
    pub(crate) operation: LocalOperationId,
    pub(crate) grant: WriterGrant,
    pub(crate) owner: InstalledOwner,
    pub(crate) target: SlotTarget,
}

impl WriterSlotBinding {
    /// Validate one complete writer binding.
    ///
    /// # Errors
    ///
    /// Returns [`ControlError::InvalidInput`] unless the assignment, expected
    /// operation, grant, installed owner and effective base all describe the
    /// same shard, node, incarnation, assignment revision and recovery/owner
    /// epoch.
    pub(crate) fn new(
        assignment: Assignment,
        operation: LocalOperationId,
        grant: WriterGrant,
        owner: InstalledOwner,
        target: SlotTarget,
    ) -> ControlResult<Self> {
        if assignment.role() != AssignmentRole::WriterIntent
            || operation.assignment() != assignment
            || operation.generation() == 0
        {
            return Err(ControlError::InvalidInput);
        }
        if grant.shard() != assignment.shard()
            || grant.node_id() != assignment.node_id()
            || grant.incarnation() != assignment.incarnation()
            || grant.assignment_revision() != assignment.assignment_revision()
        {
            return Err(ControlError::InvalidInput);
        }
        if owner.node_id() != assignment.node_id()
            || owner.incarnation() != assignment.incarnation()
            || owner.grant_id() != grant.grant_id()
            || owner.epoch() != grant.epoch()
            || owner.grant_id().recovery_generation() != grant.recovery_generation()
        {
            return Err(ControlError::InvalidInput);
        }
        if let SlotTarget::Committed(committed) = target {
            CommittedGeneration::new(
                committed.generation(),
                committed.manifest(),
                committed.publication_id(),
                committed.intent(),
            )
            .map_err(|_| ControlError::InvalidInput)?;
        }
        Ok(Self {
            assignment,
            operation,
            grant,
            owner,
            target,
        })
    }

    /// The schema version frozen in the installed grant.
    #[allow(dead_code)]
    #[must_use]
    pub(crate) const fn schema_version(&self) -> SchemaVersion {
        self.grant.schema_version()
    }

    /// The schema fingerprint frozen in the installed grant.
    #[allow(dead_code)]
    #[must_use]
    pub(crate) const fn schema_sha(&self) -> &[u8; 32] {
        self.grant.schema_sha()
    }

    /// The routing topology frozen in the installed grant.
    #[allow(dead_code)]
    #[must_use]
    pub(crate) const fn routing(&self) -> RoutingTopology {
        self.grant.routing()
    }
}

/// The closed lifecycle observation result.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum LifecycleResult {
    /// The exact reader assignment has a validated empty target installed.
    ReaderEmpty(SlotBinding),
    /// The exact reader assignment has a physically verified committed target.
    ReaderCommitted(SlotBinding),
    /// The exact writer assignment has an active installed Empty base.
    WriterEmpty(WriterSlotBinding),
    /// The exact writer assignment has an active installed committed base.
    WriterCommitted(WriterSlotBinding),
    /// The exact drained assignment released every owned local resource.
    Released { assignment: Assignment },
    /// Opening, draining, fenced, blocked, uncertain, mismatched, missing,
    /// cleanup-pending or otherwise ambiguous work.
    Unavailable,
}

impl LifecycleResult {
    /// Whether this result is positive readiness evidence.
    #[allow(dead_code)]
    #[must_use]
    pub(crate) const fn is_positive(&self) -> bool {
        matches!(
            self,
            Self::ReaderEmpty(_)
                | Self::ReaderCommitted(_)
                | Self::WriterEmpty(_)
                | Self::WriterCommitted(_)
        )
    }

    /// The observed local operation, when this result carries one.
    #[allow(dead_code)]
    #[must_use]
    pub(crate) const fn operation(&self) -> Option<LocalOperationId> {
        match self {
            Self::ReaderEmpty(binding) | Self::ReaderCommitted(binding) => Some(binding.operation),
            Self::WriterEmpty(binding) | Self::WriterCommitted(binding) => Some(binding.operation),
            Self::Released { .. } | Self::Unavailable => None,
        }
    }
}

impl From<SlotProbeResult> for LifecycleResult {
    fn from(result: SlotProbeResult) -> Self {
        match result {
            SlotProbeResult::Empty(binding) => Self::ReaderEmpty(binding),
            SlotProbeResult::Ready(binding) => Self::ReaderCommitted(binding),
            SlotProbeResult::Released { assignment } => Self::Released { assignment },
            SlotProbeResult::Unavailable => Self::Unavailable,
        }
    }
}

impl From<LifecycleResult> for SlotProbeResult {
    fn from(result: LifecycleResult) -> Self {
        match result {
            LifecycleResult::ReaderEmpty(binding) => Self::Empty(binding),
            LifecycleResult::ReaderCommitted(binding) => Self::Ready(binding),
            LifecycleResult::Released { assignment } => Self::Released { assignment },
            LifecycleResult::WriterEmpty(_)
            | LifecycleResult::WriterCommitted(_)
            | LifecycleResult::Unavailable => Self::Unavailable,
        }
    }
}

/// The exact configured logical/native and node incarnation identity of one
/// Search Node lifecycle endpoint.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct LifecycleHost {
    cluster: ClusterId,
    native: u64,
    node: NodeId,
    incarnation: Incarnation,
}

impl LifecycleHost {
    /// Build and validate one exact host identity.
    ///
    /// # Errors
    #[allow(dead_code)]
    ///
    /// Returns [`ControlError::InvalidInput`] for a zero native identity.
    pub(crate) fn new(
        cluster: ClusterId,
        native: u64,
        node: NodeId,
        incarnation: Incarnation,
    ) -> ControlResult<Self> {
        if native == 0 {
            return Err(ControlError::InvalidInput);
        }
        Ok(Self {
            cluster,
            native,
            node,
            incarnation,
        })
    }

    /// The exact logical cluster identity.
    #[must_use]
    pub(crate) const fn cluster(self) -> ClusterId {
        self.cluster
    }

    /// The exact native cluster identity.
    #[must_use]
    pub(crate) const fn native(self) -> u64 {
        self.native
    }

    /// The exact Search Node identity.
    #[must_use]
    pub(crate) const fn node(self) -> NodeId {
        self.node
    }

    /// The exact Search Node incarnation.
    #[must_use]
    pub(crate) const fn incarnation(self) -> Incarnation {
        self.incarnation
    }
}

/// The bounded local owner observation source used by the Search Node server.
///
/// The implementation reads exactly one selected owner under that owner's
/// existing synchronization and copies only the bounded typed identity out of
/// its locks. It performs no remote I/O and changes no owner state.
pub(crate) trait SlotObserver: Send + Sync {
    /// Observe one exact local slot.
    fn observe(&self, request: &LifecycleRequest) -> LifecycleResult;
}

/// Production observer over the actual reader and writer lifecycle owners.
#[allow(dead_code)]
pub(crate) struct LocalSlotObserver<S: ObjectStore + 'static> {
    cluster: ClusterId,
    native: u64,
    node: NodeId,
    incarnation: Incarnation,
    reader: Option<Arc<ReaderLifecycle<S>>>,
    writer: Option<Arc<WriterLifecycle<S>>>,
}

impl<S: ObjectStore + 'static> LocalSlotObserver<S> {
    /// Bind one observer to the exact host identity and its actual owners.
    ///
    /// # Errors
    ///
    /// Returns [`ControlError::InvalidInput`] when the native identity is zero
    /// or either supplied owner was bound to another node.
    #[allow(dead_code)]
    pub(crate) fn new(
        cluster: ClusterId,
        native: u64,
        node: NodeId,
        incarnation: Incarnation,
        reader: Option<Arc<ReaderLifecycle<S>>>,
        writer: Option<Arc<WriterLifecycle<S>>>,
    ) -> ControlResult<Self> {
        if native == 0 {
            return Err(ControlError::InvalidInput);
        }
        if reader
            .as_ref()
            .is_some_and(|lifecycle| lifecycle.owner().node() != node)
            || writer
                .as_ref()
                .is_some_and(|lifecycle| lifecycle.owner().node() != node)
        {
            return Err(ControlError::InvalidInput);
        }
        Ok(Self {
            cluster,
            native,
            node,
            incarnation,
            reader,
            writer,
        })
    }
}

impl<S: ObjectStore + 'static> SlotObserver for LocalSlotObserver<S> {
    fn observe(&self, request: &LifecycleRequest) -> LifecycleResult {
        if request.cluster != self.cluster
            || request.native != self.native
            || request.assignment.node_id() != self.node
            || request.assignment.incarnation() != self.incarnation
        {
            return LifecycleResult::Unavailable;
        }
        match request.assignment.role() {
            AssignmentRole::Reader => {
                let Some(reader) = self.reader.as_ref() else {
                    return LifecycleResult::Unavailable;
                };
                let probe = SlotProbeRequest {
                    cluster: request.cluster,
                    native: request.native,
                    assignment: request.assignment,
                    operation: request.operation,
                };
                reader.probe_slot(&probe).into()
            }
            AssignmentRole::WriterIntent => {
                let Some(writer) = self.writer.as_ref() else {
                    return LifecycleResult::Unavailable;
                };
                writer.probe_slot(request)
            }
        }
    }
}

/// A boxed fresh-enrolment admission check used by the Coordinator transport.
pub(crate) type FreshnessFuture<'a> = Pin<Box<dyn Future<Output = ControlResult<()>> + Send + 'a>>;

/// Proves one exact roster entry is durably enrolled and unrevoked.
pub(crate) trait EnrollmentFreshness: Send + Sync {
    /// Observe the existing D05-A durable enrollment binding for `entry`.
    fn verify<'a>(
        &'a self,
        entry: &'a crate::enrollment::EnrollmentEntry,
        deadline: tokio::time::Instant,
    ) -> FreshnessFuture<'a>;
}
