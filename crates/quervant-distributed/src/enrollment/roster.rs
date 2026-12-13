//! Immutable operator-provisioned enrolment roster.
//!
//! The roster is trusted configuration, not authorization on its own: an entry
//! is only usable together with the already authenticated D01 peer whose exact
//! leaf fingerprint and principal it names. It never contains credentials,
//! tokens or certificate material.

use std::fmt;

use crate::catalog::ClusterId;
use crate::control::{ControlError, ControlResult, Incarnation, NodeId};
use crate::service::{MAX_PEER_BINDINGS, PeerBinding, ServiceRole};

/// Maximum D01 principal identifier length admitted by the roster.
pub const MAX_ENROLLMENT_PRINCIPAL_BYTES: usize = 64;

/// Whether `principal` is exactly one D01 `[A-Za-z0-9_.-]` identifier of
/// `1..=64` bytes.
pub(crate) fn principal_bytes_are_valid(principal: &[u8]) -> bool {
    if principal.is_empty() || principal.len() > MAX_ENROLLMENT_PRINCIPAL_BYTES {
        return false;
    }
    principal
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(*byte, b'_' | b'.' | b'-'))
}

/// One immutable per-incarnation enrolment entry.
///
/// The D01 role is fixed to [`ServiceRole::SearchNode`]: an operator cannot
/// enrol a Coordinator, Aggregator, IndexingCoordinator or PublicationAuthority
/// identity as a durable node incarnation.
#[derive(Clone, PartialEq, Eq)]
pub struct EnrollmentEntry {
    principal_id: String,
    fingerprint: [u8; 32],
    node: NodeId,
    incarnation: Incarnation,
}

impl EnrollmentEntry {
    /// Build one validated roster entry.
    ///
    /// # Errors
    ///
    /// Reuses [`PeerBinding::new`] validation (nonzero fingerprint, valid D01
    /// principal identifier) and rejects every role other than `SearchNode` as
    /// [`ControlError::InvalidInput`].
    pub fn new(
        principal_id: impl Into<String>,
        fingerprint: [u8; 32],
        node: NodeId,
        incarnation: Incarnation,
        role: ServiceRole,
    ) -> ControlResult<Self> {
        let principal_id = principal_id.into();
        let binding = PeerBinding::new(fingerprint, principal_id.clone(), role)
            .map_err(|_| ControlError::InvalidInput)?;
        if binding.role() != ServiceRole::SearchNode {
            return Err(ControlError::InvalidInput);
        }
        Ok(Self {
            principal_id,
            fingerprint,
            node,
            incarnation,
        })
    }

    /// The exact D01 principal identifier.
    #[must_use]
    pub fn principal_id(&self) -> &str {
        &self.principal_id
    }

    /// The exact D01 principal bytes.
    #[must_use]
    pub(crate) fn principal_bytes(&self) -> &[u8] {
        self.principal_id.as_bytes()
    }

    /// The exact D01 leaf fingerprint.
    #[must_use]
    pub const fn fingerprint(&self) -> &[u8; 32] {
        &self.fingerprint
    }

    /// The exact node identity.
    #[must_use]
    pub const fn node(&self) -> NodeId {
        self.node
    }

    /// The exact node incarnation.
    #[must_use]
    pub const fn incarnation(&self) -> Incarnation {
        self.incarnation
    }

    /// The fixed D01 role of a roster entry.
    #[must_use]
    pub const fn role(&self) -> ServiceRole {
        ServiceRole::SearchNode
    }
}

impl fmt::Debug for EnrollmentEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EnrollmentEntry")
            .field("principal_id", &"<redacted>")
            .field("fingerprint", &"<redacted>")
            .field("node", &self.node)
            .field("incarnation", &self.incarnation)
            .finish()
    }
}

/// The immutable operator roster for one logical/native cluster.
///
/// The roster rejects duplicate fingerprints, duplicate principals and duplicate
/// `(node, incarnation)` pairs; it is bounded by the D01 64-peer limit. The
/// logical and native cluster identities must match the configured control
/// endpoints exactly.
#[derive(Clone)]
pub struct EnrollmentRoster {
    cluster_id: ClusterId,
    native: u64,
    entries: Vec<EnrollmentEntry>,
}

impl EnrollmentRoster {
    /// Validate and freeze one roster.
    ///
    /// # Errors
    ///
    /// Returns [`ControlError::InvalidInput`] for a zero native identity,
    /// duplicate fingerprints/principals or a duplicate `(node, incarnation)`,
    /// and [`ControlError::LimitExceeded`] beyond the D01 64-peer limit.
    pub fn new(
        cluster_id: ClusterId,
        native: u64,
        entries: Vec<EnrollmentEntry>,
    ) -> ControlResult<Self> {
        if native == 0 {
            return Err(ControlError::InvalidInput);
        }
        if entries.len() > MAX_PEER_BINDINGS {
            return Err(ControlError::LimitExceeded);
        }
        let mut fingerprints: Vec<[u8; 32]> = Vec::with_capacity(entries.len());
        let mut principals: Vec<&str> = Vec::with_capacity(entries.len());
        let mut nodes: Vec<(NodeId, Incarnation)> = Vec::with_capacity(entries.len());
        for entry in &entries {
            if entry.role() != ServiceRole::SearchNode {
                return Err(ControlError::InvalidInput);
            }
            if fingerprints.contains(entry.fingerprint()) {
                return Err(ControlError::InvalidInput);
            }
            if principals.contains(&entry.principal_id()) {
                return Err(ControlError::InvalidInput);
            }
            let pair = (entry.node(), entry.incarnation());
            if nodes.contains(&pair) {
                return Err(ControlError::InvalidInput);
            }
            fingerprints.push(*entry.fingerprint());
            principals.push(entry.principal_id());
            nodes.push(pair);
        }
        Ok(Self {
            cluster_id,
            native,
            entries,
        })
    }

    /// The logical cluster identity.
    #[must_use]
    pub const fn cluster_id(&self) -> ClusterId {
        self.cluster_id
    }

    /// The expected native etcd cluster identity.
    #[must_use]
    pub const fn native(&self) -> u64 {
        self.native
    }

    /// The frozen entries, in operator order.
    #[must_use]
    pub fn entries(&self) -> &[EnrollmentEntry] {
        &self.entries
    }

    /// Find the exact entry for one node incarnation.
    #[must_use]
    pub fn find_node(&self, node: NodeId, incarnation: Incarnation) -> Option<&EnrollmentEntry> {
        self.entries
            .iter()
            .find(|entry| entry.node == node && entry.incarnation == incarnation)
    }

    /// Find the exact entry for one D01 principal identifier.
    #[must_use]
    pub fn find_principal(&self, principal_id: &str) -> Option<&EnrollmentEntry> {
        self.entries
            .iter()
            .find(|entry| entry.principal_id == principal_id)
    }
}

impl fmt::Debug for EnrollmentRoster {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EnrollmentRoster")
            .field("cluster_id", &self.cluster_id)
            .field("native", &"<redacted>")
            .field("entries", &self.entries.len())
            .finish()
    }
}
