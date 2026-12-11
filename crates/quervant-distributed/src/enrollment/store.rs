//! Exact D05 enrolment store operations over the fenced control route.
//!
//! Every mutation is one committed D03 snapshot plus exact point reads at that
//! pinned revision. Normal binding/lookup/replay reads exactly five enrolment
//! keys (`count`, `principal`, `leaf`, `node/incarnation`, `revoked`) and never
//! performs a historical prefix scan. Only exclusive bootstrap uses a bounded
//! limit-one prefix probe.

use crate::catalog::kv::KvPair;
use crate::control::backend::{
    ControlBackend, ControlCompare, ControlWrite, EnrollmentKind, EnrollmentTxn,
};
use crate::control::store::{CommitOutcome, Snapshot, Store};
use crate::control::{ControlError, ControlResult, Incarnation, LeaderProof, NodeId};

use super::codec::{
    EnrollmentBinding, decode_binding, decode_count, decode_denial, encode_binding, encode_count,
    encode_denial,
};
use super::config::{EnrollmentConfig, EnrollmentPeer};
use super::keys::{
    MAX_ENROLLMENT_COUNT, count_key, enrollment_prefix, leaf_key, node_key, principal_key,
    revoked_key,
};

/// The outcome of exclusive enrolment bootstrap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootstrapOutcome {
    /// This invocation created the zero lifetime counter.
    Created,
    /// The namespace already had a canonical counter; nothing was written.
    AlreadyInitialized,
    /// A lost acknowledgment was proven durable and the original Coordinator
    /// ownership still holds at the fresh observation.
    DurableObserved,
    /// A lost acknowledgment was proven durable, but the original Coordinator
    /// ownership or current membership has since been lost.
    DurableNoAdmission,
}

/// The outcome of one exact binding request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindOutcome {
    /// This invocation created the three indexes and incremented the counter.
    Bound,
    /// The exact tuple already existed; this invocation made no write.
    AlreadyBound,
    /// A lost acknowledgment was proven durable and the original Coordinator
    /// ownership, current membership and absent denial still hold at the fresh
    /// observation.
    DurableObserved,
    /// A lost acknowledgment was proven durable, but original Coordinator
    /// ownership, current membership or the absent-denial evidence has since
    /// been lost. No current admission is implied.
    DurableNoAdmission,
}

/// The outcome of one permanent denial request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DenialOutcome {
    /// This invocation created the denial record.
    Revoked,
    /// The exact denial record already existed; no write was made.
    AlreadyRevoked,
    /// A lost acknowledgment was proven durable and the original Coordinator
    /// ownership still holds at the fresh observation.
    DurableObserved,
    /// A lost acknowledgment was proven durable, but the original Coordinator
    /// ownership or current membership has since been lost.
    DurableNoAdmission,
}

/// One sealed historical observation.
///
/// It proves the durable tuple but carries no current-admission or caller
/// authority.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct HistoricalBinding {
    binding: EnrollmentBinding,
}

impl HistoricalBinding {
    /// The exact durable binding tuple.
    #[must_use]
    pub const fn binding(&self) -> &EnrollmentBinding {
        &self.binding
    }
}

/// One exact current/historical lookup result.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum EnrollmentObservation {
    /// The tuple is durable and current membership/leadership still passes.
    Current(EnrollmentBinding),
    /// The tuple is durable but cannot confer current admission.
    Historical(EnrollmentBinding),
}

pub(super) struct EnrollmentReads {
    pub(super) count: Option<KvPair>,
    pub(super) principal: Option<KvPair>,
    pub(super) leaf: Option<KvPair>,
    pub(super) node: Option<KvPair>,
    pub(super) revoked: Option<KvPair>,
}

pub(super) enum Evaluation {
    Bound(EnrollmentBinding, u64),
    Revoked(EnrollmentBinding),
    Absent,
}

/// Borrowed exact principal/leaf/node/denial observations at one anchor.
pub(super) struct BindingReads<'a> {
    pub(super) principal: Option<&'a KvPair>,
    pub(super) leaf: Option<&'a KvPair>,
    pub(super) node: Option<&'a KvPair>,
    pub(super) revoked: Option<&'a KvPair>,
}

pub(super) fn binding_from_peer(
    config: &EnrollmentConfig,
    peer: &EnrollmentPeer,
) -> ControlResult<EnrollmentBinding> {
    EnrollmentBinding::new(
        config.cluster_id(),
        config.native(),
        peer.node(),
        peer.incarnation(),
        peer.binding().role(),
        peer.binding().principal_id(),
        *peer.binding().fingerprint(),
    )
}

pub(super) fn decode_count_pair(
    pair: &KvPair,
    cluster: crate::catalog::ClusterId,
    native: u64,
) -> ControlResult<u64> {
    if pair.lease != 0 || pair.version <= 0 {
        return Err(ControlError::CorruptMetadata);
    }
    let count = decode_count(&pair.value, cluster, native)?;
    if u64::try_from(pair.version).ok() != count.checked_add(1) {
        return Err(ControlError::CorruptMetadata);
    }
    Ok(count)
}

fn decode_index_pair(
    pair: &KvPair,
    expected_key: &[u8],
    cluster: crate::catalog::ClusterId,
    native: u64,
) -> ControlResult<EnrollmentBinding> {
    if pair.key != expected_key || pair.lease != 0 || pair.version != 1 {
        return Err(ControlError::CorruptMetadata);
    }
    let binding = decode_binding(&pair.value, cluster, native)?;
    let canonical = expected_key == principal_key(cluster, binding.principal_bytes())
        || expected_key == leaf_key(cluster, binding.fingerprint())
        || expected_key == node_key(cluster, binding.node(), binding.incarnation());
    if !canonical {
        return Err(ControlError::CorruptMetadata);
    }
    Ok(binding)
}

fn decode_denial_pair(
    pair: &KvPair,
    expected_key: &[u8],
    cluster: crate::catalog::ClusterId,
    native: u64,
) -> ControlResult<EnrollmentBinding> {
    if pair.key != expected_key || pair.lease != 0 || pair.version != 1 {
        return Err(ControlError::CorruptMetadata);
    }
    let binding = decode_denial(&pair.value, cluster, native)?;
    if expected_key != revoked_key(cluster, binding.principal_bytes()) {
        return Err(ControlError::CorruptMetadata);
    }
    Ok(binding)
}

pub(super) fn evaluate_binding(
    reads: BindingReads<'_>,
    count: Option<&KvPair>,
    expected: &EnrollmentBinding,
    cluster: crate::catalog::ClusterId,
    native: u64,
) -> ControlResult<Evaluation> {
    let principal_key = principal_key(cluster, expected.principal_bytes());
    let leaf_key = leaf_key(cluster, expected.fingerprint());
    let node_key = node_key(cluster, expected.node(), expected.incarnation());
    let revoked_key = revoked_key(cluster, expected.principal_bytes());
    let present = [
        reads.principal.is_some(),
        reads.leaf.is_some(),
        reads.node.is_some(),
    ];
    if present.iter().all(|value| !*value) {
        // A denial never substitutes for the complete binding it denies.
        if reads.revoked.is_some() {
            return Err(ControlError::CorruptMetadata);
        }
        return Ok(Evaluation::Absent);
    }
    if !present.iter().all(|value| *value) {
        return Err(ControlError::CorruptMetadata);
    }
    let principal_binding = decode_index_pair(
        reads.principal.ok_or(ControlError::CorruptMetadata)?,
        &principal_key,
        cluster,
        native,
    )?;
    let leaf_binding = decode_index_pair(
        reads.leaf.ok_or(ControlError::CorruptMetadata)?,
        &leaf_key,
        cluster,
        native,
    )?;
    let node_binding = decode_index_pair(
        reads.node.ok_or(ControlError::CorruptMetadata)?,
        &node_key,
        cluster,
        native,
    )?;
    if !principal_binding.is_same(&leaf_binding) || !principal_binding.is_same(&node_binding) {
        return Err(ControlError::CorruptMetadata);
    }
    if !principal_binding.is_same(expected) {
        return Err(ControlError::Conflict);
    }
    let count = decode_count_pair(count.ok_or(ControlError::CorruptMetadata)?, cluster, native)?;
    if count == 0 {
        return Err(ControlError::CorruptMetadata);
    }
    if let Some(pair) = reads.revoked {
        let denial = decode_denial_pair(pair, &revoked_key, cluster, native)?;
        if denial.is_same(&principal_binding) {
            return Ok(Evaluation::Revoked(denial));
        }
        return Err(ControlError::CorruptMetadata);
    }
    Ok(Evaluation::Bound(principal_binding, count))
}

fn evaluate(
    reads: &EnrollmentReads,
    expected: &EnrollmentBinding,
    cluster: crate::catalog::ClusterId,
    native: u64,
) -> ControlResult<Evaluation> {
    evaluate_binding(
        BindingReads {
            principal: reads.principal.as_ref(),
            leaf: reads.leaf.as_ref(),
            node: reads.node.as_ref(),
            revoked: reads.revoked.as_ref(),
        },
        reads.count.as_ref(),
        expected,
        cluster,
        native,
    )
}

pub(super) async fn read_binding_keys<B: ControlBackend>(
    store: &mut Store<B>,
    deadline: tokio::time::Instant,
    expected: &EnrollmentBinding,
    revision: i64,
) -> ControlResult<EnrollmentReads> {
    let cluster = store.cluster_id();
    let principal = store
        .read_exact(
            deadline,
            principal_key(cluster, expected.principal_bytes()),
            revision,
        )
        .await?;
    let leaf = store
        .read_exact(
            deadline,
            leaf_key(cluster, expected.fingerprint()),
            revision,
        )
        .await?;
    let node = store
        .read_exact(
            deadline,
            node_key(cluster, expected.node(), expected.incarnation()),
            revision,
        )
        .await?;
    let revoked = store
        .read_exact(
            deadline,
            revoked_key(cluster, expected.principal_bytes()),
            revision,
        )
        .await?;
    Ok(EnrollmentReads {
        count: None,
        principal,
        leaf,
        node,
        revoked,
    })
}

async fn read_enrollment_keys<B: ControlBackend>(
    store: &mut Store<B>,
    deadline: tokio::time::Instant,
    expected: &EnrollmentBinding,
    revision: i64,
) -> ControlResult<EnrollmentReads> {
    let cluster = store.cluster_id();
    let count = store
        .read_exact(deadline, count_key(cluster), revision)
        .await?;
    let mut reads = read_binding_keys(store, deadline, expected, revision).await?;
    reads.count = count;
    Ok(reads)
}

fn leader_pair(snapshot: &Snapshot) -> ControlResult<&KvPair> {
    let pair = snapshot
        .leader_pair
        .as_ref()
        .ok_or(ControlError::NotLeader)?;
    if pair.lease <= 0 {
        return Err(ControlError::CorruptMetadata);
    }
    Ok(pair)
}

fn current_membership(snapshot: &Snapshot, node: NodeId, incarnation: Incarnation) -> bool {
    if snapshot.leader.is_none() {
        return false;
    }
    let Some(profile) = snapshot.state.profile(node) else {
        return false;
    };
    if profile.mode != crate::control::NodeMode::Enabled {
        return false;
    }
    if snapshot.epoch(node) != Some(incarnation) {
        return false;
    }
    let Some(obs) = snapshot.nodes.get(&node) else {
        return false;
    };
    let Some(live) = &obs.live else {
        return false;
    };
    let Some(pair) = &obs.live_pair else {
        return false;
    };
    live.incarnation == incarnation
        && live.lease_id > 0
        && pair.lease > 0
        && pair.lease == live.lease_id
}

fn build_binding_compares(
    snapshot: &Snapshot,
    cluster: crate::catalog::ClusterId,
    expected: &EnrollmentBinding,
    count_pair: &KvPair,
) -> ControlResult<Vec<ControlCompare>> {
    let mut compares = snapshot.provisioning_guards()?;
    let obs = snapshot
        .nodes
        .get(&expected.node())
        .ok_or(ControlError::CorruptMetadata)?;
    let epoch = obs
        .epoch_pair
        .as_ref()
        .ok_or(ControlError::InvalidLifecycle)?;
    let live = obs
        .live_pair
        .as_ref()
        .ok_or(ControlError::InvalidLifecycle)?;
    for pair in [epoch, live] {
        compares.push(ControlCompare::ModRevisionEq(
            pair.key.clone(),
            pair.mod_revision,
        ));
        compares.push(ControlCompare::ValueEq(
            pair.key.clone(),
            pair.value.clone(),
        ));
    }
    compares.push(ControlCompare::LeaseEq(live.key.clone(), live.lease));
    compares.push(ControlCompare::ModRevisionEq(
        count_pair.key.clone(),
        count_pair.mod_revision,
    ));
    compares.push(ControlCompare::ValueEq(
        count_pair.key.clone(),
        count_pair.value.clone(),
    ));
    compares.push(ControlCompare::VersionEq(
        revoked_key(cluster, expected.principal_bytes()),
        0,
    ));
    for key in [
        principal_key(cluster, expected.principal_bytes()),
        leaf_key(cluster, expected.fingerprint()),
        node_key(cluster, expected.node(), expected.incarnation()),
    ] {
        compares.push(ControlCompare::VersionEq(key, 0));
    }
    Ok(compares)
}

async fn reobserve_bind<B: ControlBackend>(
    store: &mut Store<B>,
    deadline: tokio::time::Instant,
    owner: &LeaderProof<'_>,
    expected: &EnrollmentBinding,
    prior_count: u64,
) -> ControlResult<BindOutcome> {
    let Ok(snapshot) = store.snapshot(deadline, None, Some(expected.node())).await else {
        return Err(ControlError::AmbiguousWrite);
    };
    let reads = match read_enrollment_keys(store, deadline, expected, snapshot.revision).await {
        Ok(reads) => reads,
        Err(_) => return Err(ControlError::AmbiguousWrite),
    };
    // A later unrelated binding is allowed to have advanced the canonical
    // counter; the exact tuple must still be proven present and the counter
    // must strictly exceed the pre-submission value.
    let Some(at_least) = prior_count.checked_add(1) else {
        return Err(ControlError::AmbiguousWrite);
    };
    match evaluate(&reads, expected, store.cluster_id(), store.native()) {
        Ok(Evaluation::Bound(binding, count)) if binding.is_same(expected) && count >= at_least => {
            let admission = owner.current_at(&snapshot, deadline)
                && current_membership(&snapshot, expected.node(), expected.incarnation());
            if admission {
                Ok(BindOutcome::DurableObserved)
            } else {
                Ok(BindOutcome::DurableNoAdmission)
            }
        }
        // An exact denial or a malformed/partial tuple cannot be attributed to
        // this invocation and never restores the old session.
        Ok(Evaluation::Revoked(_)) => Ok(BindOutcome::DurableNoAdmission),
        _ => Err(ControlError::AmbiguousWrite),
    }
}

/// Create the exclusive zero lifetime counter at a fresh pinned snapshot.
pub(crate) async fn bootstrap_enrollment_in<B: ControlBackend>(
    store: &mut Store<B>,
    deadline: tokio::time::Instant,
    config: &EnrollmentConfig,
    snapshot: &Snapshot,
    owner: &LeaderProof<'_>,
) -> ControlResult<BootstrapOutcome> {
    config.validate_for(store.cluster_id(), store.native())?;
    owner.validate(snapshot)?;
    leader_pair(snapshot)?;
    let cluster = store.cluster_id();
    let prefix = enrollment_prefix(cluster);
    let count = count_key(cluster);
    let probe = store
        .read_prefix(deadline, &prefix, Some(snapshot.revision), 1)
        .await?;
    if !probe.pairs.is_empty() {
        let Some(pair) = store
            .read_exact(deadline, count.clone(), snapshot.revision)
            .await?
        else {
            return Err(ControlError::CorruptMetadata);
        };
        decode_count_pair(&pair, cluster, store.native())?;
        return Ok(BootstrapOutcome::AlreadyInitialized);
    }
    let value = encode_count(cluster, store.native(), 0)?;
    let mut compares = snapshot.provisioning_guards()?;
    compares.push(ControlCompare::PrefixVersionZero(prefix));
    compares.push(ControlCompare::VersionEq(count.clone(), 0));
    let spec = EnrollmentTxn {
        kind: EnrollmentKind::Bootstrap,
        cluster,
        native: store.native(),
        compares,
        writes: vec![ControlWrite::Put {
            key: count.clone(),
            value,
            lease: None,
        }],
    };
    match store
        .submit_enrollment(deadline, spec, snapshot.revision)
        .await
    {
        Ok(CommitOutcome::Committed { .. }) => Ok(BootstrapOutcome::Created),
        Ok(CommitOutcome::Conflict) => Err(ControlError::Conflict),
        Err(ControlError::AmbiguousWrite) => {
            let Ok(fresh) = store.snapshot(deadline, None, None).await else {
                return Err(ControlError::AmbiguousWrite);
            };
            let Some(pair) = store.read_exact(deadline, count, fresh.revision).await? else {
                return Err(ControlError::AmbiguousWrite);
            };
            decode_count_pair(&pair, cluster, store.native())?;
            if owner.current_at(&fresh, deadline) {
                Ok(BootstrapOutcome::DurableObserved)
            } else {
                Ok(BootstrapOutcome::DurableNoAdmission)
            }
        }
        Err(error) => Err(error),
    }
}

/// Create one exact immutable binding tuple.
pub(crate) async fn bind_enrollment<B: ControlBackend>(
    store: &mut Store<B>,
    deadline: tokio::time::Instant,
    config: &EnrollmentConfig,
    snapshot: &Snapshot,
    owner: &LeaderProof<'_>,
    node: NodeId,
    incarnation: Incarnation,
) -> ControlResult<BindOutcome> {
    config.validate_for(store.cluster_id(), store.native())?;
    let peer = config.peer_for_node(node, incarnation)?;
    let expected = binding_from_peer(config, peer)?;
    owner.validate(snapshot)?;
    leader_pair(snapshot)?;
    let reads = read_enrollment_keys(store, deadline, &expected, snapshot.revision).await?;
    // A permanent denial and a malformed/foreign tuple are reported before a
    // membership check, so revoked or corrupt state cannot be masked by a
    // stale epoch or live lease.
    match evaluate(&reads, &expected, store.cluster_id(), store.native())? {
        Evaluation::Revoked(_) => return Err(ControlError::Revoked),
        Evaluation::Bound(binding, _) if binding.is_same(&expected) => {
            if !current_membership(snapshot, node, incarnation) {
                return Err(ControlError::InvalidLifecycle);
            }
            return Ok(BindOutcome::AlreadyBound);
        }
        Evaluation::Absent => {}
        Evaluation::Bound(..) => return Err(ControlError::Conflict),
    }
    if !current_membership(snapshot, node, incarnation) {
        return Err(ControlError::InvalidLifecycle);
    }
    let count_pair = reads.count.as_ref().ok_or(ControlError::CorruptMetadata)?;
    let prior_count = decode_count_pair(count_pair, store.cluster_id(), store.native())?;
    if prior_count >= MAX_ENROLLMENT_COUNT {
        return Err(ControlError::LimitExceeded);
    }
    let cluster = store.cluster_id();
    let compares = build_binding_compares(snapshot, cluster, &expected, count_pair)?;
    let value = encode_binding(&expected)?;
    let writes = vec![
        ControlWrite::Put {
            key: count_key(cluster),
            value: encode_count(cluster, store.native(), prior_count + 1)?,
            lease: None,
        },
        ControlWrite::Put {
            key: principal_key(cluster, expected.principal_bytes()),
            value: value.clone(),
            lease: None,
        },
        ControlWrite::Put {
            key: leaf_key(cluster, expected.fingerprint()),
            value: value.clone(),
            lease: None,
        },
        ControlWrite::Put {
            key: node_key(cluster, expected.node(), expected.incarnation()),
            value,
            lease: None,
        },
    ];
    let spec = EnrollmentTxn {
        kind: EnrollmentKind::Bind(expected.clone()),
        cluster,
        native: store.native(),
        compares,
        writes,
    };
    match store
        .submit_enrollment(deadline, spec, snapshot.revision)
        .await
    {
        Ok(CommitOutcome::Committed { .. }) => Ok(BindOutcome::Bound),
        Ok(CommitOutcome::Conflict) => Err(ControlError::Conflict),
        Err(ControlError::AmbiguousWrite) => {
            reobserve_bind(store, deadline, owner, &expected, prior_count).await
        }
        Err(error) => Err(error),
    }
}

/// Append one permanent denial record for an already durable exact binding.
pub(crate) async fn deny_enrollment<B: ControlBackend>(
    store: &mut Store<B>,
    deadline: tokio::time::Instant,
    config: &EnrollmentConfig,
    snapshot: &Snapshot,
    owner: &LeaderProof<'_>,
    node: NodeId,
    incarnation: Incarnation,
) -> ControlResult<DenialOutcome> {
    config.validate_for(store.cluster_id(), store.native())?;
    let peer = config.peer_for_node(node, incarnation)?;
    let expected = binding_from_peer(config, peer)?;
    owner.validate(snapshot)?;
    leader_pair(snapshot)?;
    let reads = read_enrollment_keys(store, deadline, &expected, snapshot.revision).await?;
    match evaluate(&reads, &expected, store.cluster_id(), store.native())? {
        Evaluation::Revoked(denial) if denial.is_same(&expected) => {
            return Ok(DenialOutcome::AlreadyRevoked);
        }
        Evaluation::Revoked(_) => return Err(ControlError::CorruptMetadata),
        Evaluation::Absent => return Err(ControlError::NotFound),
        Evaluation::Bound(binding, _) if binding.is_same(&expected) => {}
        Evaluation::Bound(..) => return Err(ControlError::Conflict),
    }
    let cluster = store.cluster_id();
    let mut compares = snapshot.provisioning_guards()?;
    for pair in [
        reads.principal.as_ref(),
        reads.leaf.as_ref(),
        reads.node.as_ref(),
    ] {
        let pair = pair.ok_or(ControlError::CorruptMetadata)?;
        compares.push(ControlCompare::ModRevisionEq(
            pair.key.clone(),
            pair.mod_revision,
        ));
        compares.push(ControlCompare::ValueEq(
            pair.key.clone(),
            pair.value.clone(),
        ));
    }
    compares.push(ControlCompare::VersionEq(
        revoked_key(cluster, expected.principal_bytes()),
        0,
    ));
    let spec = EnrollmentTxn {
        kind: EnrollmentKind::Deny(expected.clone()),
        cluster,
        native: store.native(),
        compares,
        writes: vec![ControlWrite::Put {
            key: revoked_key(cluster, expected.principal_bytes()),
            value: encode_denial(&expected)?,
            lease: None,
        }],
    };
    match store
        .submit_enrollment(deadline, spec, snapshot.revision)
        .await
    {
        Ok(CommitOutcome::Committed { .. }) => Ok(DenialOutcome::Revoked),
        Ok(CommitOutcome::Conflict) => Err(ControlError::Conflict),
        Err(ControlError::AmbiguousWrite) => {
            let Ok(fresh) = store.snapshot(deadline, None, Some(node)).await else {
                return Err(ControlError::AmbiguousWrite);
            };
            let Ok(reads) = read_enrollment_keys(store, deadline, &expected, fresh.revision).await
            else {
                return Err(ControlError::AmbiguousWrite);
            };
            let exact = matches!(
                evaluate(&reads, &expected, store.cluster_id(), store.native()),
                Ok(Evaluation::Revoked(denial)) if denial.is_same(&expected)
            );
            if !exact {
                return Err(ControlError::AmbiguousWrite);
            }
            if owner.current_at(&fresh, deadline) {
                Ok(DenialOutcome::DurableObserved)
            } else {
                Ok(DenialOutcome::DurableNoAdmission)
            }
        }
        Err(error) => Err(error),
    }
}

/// Observe one exact tuple and report whether it currently admits.
pub(crate) async fn current_observation<B: ControlBackend>(
    store: &mut Store<B>,
    deadline: tokio::time::Instant,
    config: &EnrollmentConfig,
    node: NodeId,
    incarnation: Incarnation,
    snapshot: &Snapshot,
) -> ControlResult<EnrollmentObservation> {
    config.validate_for(store.cluster_id(), store.native())?;
    let peer = config.peer_for_node(node, incarnation)?;
    let expected = binding_from_peer(config, peer)?;
    let reads = read_enrollment_keys(store, deadline, &expected, snapshot.revision).await?;
    match evaluate(&reads, &expected, store.cluster_id(), store.native())? {
        Evaluation::Revoked(_) => Err(ControlError::Revoked),
        Evaluation::Absent => Err(ControlError::NotFound),
        Evaluation::Bound(binding, _) if binding.is_same(&expected) => {
            if current_membership(snapshot, node, incarnation) {
                Ok(EnrollmentObservation::Current(binding))
            } else {
                Ok(EnrollmentObservation::Historical(binding))
            }
        }
        Evaluation::Bound(..) => Err(ControlError::Conflict),
    }
}

/// Observe one exact historical tuple without granting current admission.
pub(crate) async fn historical_binding<B: ControlBackend>(
    store: &mut Store<B>,
    deadline: tokio::time::Instant,
    config: &EnrollmentConfig,
    node: NodeId,
    incarnation: Incarnation,
) -> ControlResult<HistoricalBinding> {
    config.validate_for(store.cluster_id(), store.native())?;
    let peer = config.peer_for_node(node, incarnation)?;
    let expected = binding_from_peer(config, peer)?;
    let guard = store.admit(deadline).await?;
    let reads = read_enrollment_keys(store, deadline, &expected, guard.view.revision()).await?;
    match evaluate(&reads, &expected, store.cluster_id(), store.native())? {
        Evaluation::Revoked(_) => Err(ControlError::Revoked),
        Evaluation::Absent => Err(ControlError::NotFound),
        Evaluation::Bound(binding, _) if binding.is_same(&expected) => {
            Ok(HistoricalBinding { binding })
        }
        Evaluation::Bound(..) => Err(ControlError::Conflict),
    }
}
