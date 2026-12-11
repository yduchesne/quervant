//! Trusted immutable D05 enrolment configuration.
//!
//! The configuration is supplied out of band by the Coordinator operator. Each
//! entry binds one already-configured D01 [`PeerBinding`] to exactly one node
//! and incarnation. It carries no credential material and cannot be assembled
//! from a request: the Coordinator validates it against the actual connector
//! cluster/native identities before any store operation.

use std::fmt;

use crate::catalog::ClusterId;
use crate::control::{ControlError, ControlResult, Incarnation, NodeId};
use crate::service::{PeerBinding, ServiceRole};

use super::keys::MAX_ENROLLMENT_PEERS;

/// One trusted principal -> node/incarnation enrolment entry.
#[derive(Clone)]
pub struct EnrollmentPeer {
    binding: PeerBinding,
    node: NodeId,
    incarnation: Incarnation,
}

impl EnrollmentPeer {
    /// Build one entry from a D01 binding and an exact node/incarnation.
    ///
    /// # Errors
    ///
    /// The D01 role must be [`ServiceRole::SearchNode`] and the node and
    /// incarnation must be nonzero.
    pub fn new(
        binding: PeerBinding,
        node: NodeId,
        incarnation: Incarnation,
    ) -> ControlResult<Self> {
        if binding.role() != ServiceRole::SearchNode || node.get() == 0 || incarnation.get() == 0 {
            return Err(ControlError::InvalidInput);
        }
        Ok(Self {
            binding,
            node,
            incarnation,
        })
    }

    /// The configured D01 binding.
    #[must_use]
    pub fn binding(&self) -> &PeerBinding {
        &self.binding
    }

    /// The exact node.
    #[must_use]
    pub const fn node(&self) -> NodeId {
        self.node
    }

    /// The exact incarnation.
    #[must_use]
    pub const fn incarnation(&self) -> Incarnation {
        self.incarnation
    }
}

impl fmt::Debug for EnrollmentPeer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EnrollmentPeer")
            .field("principal", &"<redacted>")
            .field("fingerprint", &"<redacted>")
            .field("role", &self.binding.role())
            .field("node", &self.node)
            .field("incarnation", &self.incarnation)
            .finish()
    }
}

/// Immutable trusted D05 enrolment configuration.
#[derive(Clone)]
pub struct EnrollmentConfig {
    cluster: ClusterId,
    native: u64,
    peers: Vec<EnrollmentPeer>,
}

impl EnrollmentConfig {
    /// Validate one complete allowlist.
    ///
    /// # Errors
    ///
    /// Rejects an empty native identity, more than 64 entries, a non-SearchNode
    /// entry, or duplicate principal, fingerprint or node identity.
    pub fn new(cluster: ClusterId, native: u64, peers: Vec<EnrollmentPeer>) -> ControlResult<Self> {
        if native == 0 || peers.len() > MAX_ENROLLMENT_PEERS {
            return Err(ControlError::InvalidInput);
        }
        for (index, peer) in peers.iter().enumerate() {
            if peer.binding.role() != ServiceRole::SearchNode
                || peer.binding.fingerprint().iter().all(|byte| *byte == 0)
                || peer.node.get() == 0
                || peer.incarnation.get() == 0
            {
                return Err(ControlError::InvalidInput);
            }
            for other in &peers[index + 1..] {
                if peer.binding.fingerprint() == other.binding.fingerprint()
                    || peer.binding.principal_id() == other.binding.principal_id()
                    || peer.node == other.node
                {
                    return Err(ControlError::InvalidInput);
                }
            }
        }
        Ok(Self {
            cluster,
            native,
            peers,
        })
    }

    /// The configured logical cluster identity.
    #[must_use]
    pub const fn cluster_id(&self) -> ClusterId {
        self.cluster
    }

    /// The configured native etcd cluster id.
    #[must_use]
    pub const fn native(&self) -> u64 {
        self.native
    }

    /// The immutable configured entries.
    #[must_use]
    pub fn peers(&self) -> &[EnrollmentPeer] {
        &self.peers
    }

    /// Validate this configuration against the connected cluster identities.
    ///
    /// # Errors
    ///
    /// Returns `WrongCluster` when either configured identity differs.
    pub fn validate_for(&self, cluster: ClusterId, native: u64) -> ControlResult<()> {
        if self.cluster != cluster || self.native != native {
            return Err(ControlError::WrongCluster);
        }
        Ok(())
    }

    pub(crate) fn peer_for_node(
        &self,
        node: NodeId,
        incarnation: Incarnation,
    ) -> ControlResult<&EnrollmentPeer> {
        self.peers
            .iter()
            .find(|peer| peer.node == node && peer.incarnation == incarnation)
            .ok_or(ControlError::NotFound)
    }

    pub(crate) fn peer_for_fingerprint(
        &self,
        fingerprint: &[u8; 32],
        principal_id: &str,
    ) -> Option<&EnrollmentPeer> {
        self.peers.iter().find(|peer| {
            peer.binding.fingerprint() == fingerprint && peer.binding.principal_id() == principal_id
        })
    }
}

impl fmt::Debug for EnrollmentConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EnrollmentConfig")
            .field("cluster_id", &self.cluster)
            .field("native", &self.native)
            .field("peers", &self.peers.len())
            .finish()
    }
}
