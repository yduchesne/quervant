//! Operation-scoped exact participant proofs for reserved D05 transactions.
//!
//! A proof set is built only from the trusted [`EnrollmentConfig`] and exact
//! QENR point reads at one admitted anchor. It shares one count read across all
//! participants, reads the four exact principal/leaf/node/denial keys per
//! participant and never scans a prefix. The resulting value is confined to the
//! transaction that carries it and cannot be constructed from caller-supplied
//! identities outside this crate.

use crate::catalog::ClusterId;
use crate::control::backend::ControlBackend;
use crate::control::store::{Snapshot, Store};
use crate::control::{ControlError, ControlResult, Incarnation, NodeId, types::MAX_NODES};

use super::EnrollmentBinding;
use super::config::EnrollmentConfig;
use super::keys::count_key;
use super::store::{
    BindingReads, Evaluation, binding_from_peer, decode_count_pair, evaluate_binding,
    read_binding_keys,
};

/// One immutable, anchor-bound proof that every participant has an exact
/// current-history enrolment tuple and no denial at the same revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EnrollmentProofSet {
    cluster: ClusterId,
    native: u64,
    anchor: i64,
    bindings: Vec<EnrollmentBinding>,
}

impl EnrollmentProofSet {
    /// Read the canonical counter once and prove each configured participant.
    ///
    /// At most `1 + 4 * participants` exact QENR point reads are issued and no
    /// history scan is performed.
    // Reserved for the D05 grant/desired callers delivered after D05-A.
    #[allow(dead_code)]
    pub(crate) async fn prove<B: ControlBackend>(
        store: &mut Store<B>,
        deadline: tokio::time::Instant,
        config: &EnrollmentConfig,
        snapshot: &Snapshot,
        participants: &[(NodeId, Incarnation)],
    ) -> ControlResult<Self> {
        config.validate_for(store.cluster_id(), store.native())?;
        if participants.is_empty() || participants.len() > MAX_NODES {
            return Err(ControlError::CorruptMetadata);
        }
        let cluster = store.cluster_id();
        let native = store.native();
        let anchor = snapshot.revision;
        let count = store
            .read_exact(deadline, count_key(cluster), anchor)
            .await?
            .ok_or(ControlError::CorruptMetadata)?;
        decode_count_pair(&count, cluster, native)?;
        let mut bindings: Vec<EnrollmentBinding> = Vec::with_capacity(participants.len());
        for &(node, incarnation) in participants {
            let peer = config.peer_for_node(node, incarnation)?;
            let expected = binding_from_peer(config, peer)?;
            let reads = read_binding_keys(store, deadline, &expected, anchor).await?;
            let binding = match evaluate_binding(
                BindingReads {
                    principal: reads.principal.as_ref(),
                    leaf: reads.leaf.as_ref(),
                    node: reads.node.as_ref(),
                    revoked: reads.revoked.as_ref(),
                },
                Some(&count),
                &expected,
                cluster,
                native,
            )? {
                Evaluation::Bound(binding, _) if binding.is_same(&expected) => binding,
                Evaluation::Revoked(_) => return Err(ControlError::Revoked),
                Evaluation::Absent => return Err(ControlError::NotFound),
                Evaluation::Bound(..) => return Err(ControlError::Conflict),
            };
            if bindings.iter().any(|existing| {
                existing.principal_bytes() == binding.principal_bytes()
                    || existing.fingerprint() == binding.fingerprint()
                    || (existing.node() == binding.node()
                        && existing.incarnation() == binding.incarnation())
            }) {
                return Err(ControlError::CorruptMetadata);
            }
            bindings.push(binding);
        }
        Ok(Self {
            cluster,
            native,
            anchor,
            bindings,
        })
    }

    /// The exact admitted anchor revision the proofs were read at.
    #[allow(dead_code)]
    pub(crate) const fn anchor(&self) -> i64 {
        self.anchor
    }

    /// The exact proven participant tuples.
    pub(crate) fn bindings(&self) -> &[EnrollmentBinding] {
        &self.bindings
    }

    /// Re-check the operation-scoped proof shape before submission.
    pub(crate) fn validate(&self, cluster: ClusterId, native: u64) -> ControlResult<()> {
        if self.cluster != cluster
            || self.native != native
            || self.native == 0
            || self.anchor <= 0
            || self.bindings.is_empty()
            || self.bindings.len() > MAX_NODES
        {
            return Err(ControlError::CorruptMetadata);
        }
        for (index, binding) in self.bindings.iter().enumerate() {
            if self.bindings[index + 1..].iter().any(|other| {
                other.principal_bytes() == binding.principal_bytes()
                    || other.fingerprint() == binding.fingerprint()
                    || (other.node() == binding.node()
                        && other.incarnation() == binding.incarnation())
            }) {
                return Err(ControlError::CorruptMetadata);
            }
        }
        Ok(())
    }
}
