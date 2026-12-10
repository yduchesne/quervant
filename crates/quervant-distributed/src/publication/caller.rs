//! D04-G2 sealed publication caller contexts.
//!
//! A [`PublicationCaller`] is the only type the operational publication path
//! accepts as proof of *who* is asking. It has private fields and exactly two
//! forms:
//!
//! * the **node** form, minted from a verified D01 [`Principal`] together with a
//!   trusted [`NodeEnrollment`] binding that maps that principal to one exact
//!   node/incarnation. The authenticated role must be
//!   [`ServiceRole::SearchNode`];
//! * the **recovery** form, minted only inside the trusted Coordinator/Authority
//!   control-plane path (see `Coordinator::recover_publication`).
//!
//! Neither form is a bearer token, a grant, an activation or a durable
//! acknowledgement. A request field, a grant id, an etcd row or a certificate
//! principal id on its own can never mint one: [`Principal`] has no public
//! constructor, so the node form can only be derived from an identity that D01
//! already authenticated.
//!
//! Production node issuance remains **closed**: D05 owns durable incarnation
//! enrolment, so this build exposes no configured enrolment source and no
//! service/RPC wiring. [`NodeEnrollment`] and [`PublicationCaller::node`] are the
//! pure, reusable seam D05 will feed; crate-internal tests construct the same
//! values directly.

use std::fmt;

use crate::control::{Incarnation, NodeId};
use crate::service::{Principal, ServiceRole};

/// Maximum admitted principal identifier length, matching D01 admission.
pub const MAX_ENROLLED_PRINCIPAL_BYTES: usize = 64;

/// Why a sealed publication caller could not be minted.
///
/// The set is closed: no variant carries a principal, node or provider value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallerError {
    /// The enrolment binding is empty, over-long or not a D01 principal id.
    InvalidEnrollment,
    /// The authenticated principal is not a `SearchNode`.
    WrongRole,
    /// The authenticated principal is not the enrolled identity.
    NotEnrolled,
    /// The caller form is not a node identity (the recovery form cannot publish).
    NotANode,
}

impl fmt::Display for CallerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidEnrollment => "invalid publication node enrollment",
            Self::WrongRole => "publication caller role is not a search node",
            Self::NotEnrolled => "publication caller is not enrolled for this node",
            Self::NotANode => "publication caller is not a node identity",
        })
    }
}

impl std::error::Error for CallerError {}

/// One trusted operator enrolment binding: D01 principal -> node/incarnation.
///
/// The binding is configuration, not authorization on its own: it is only
/// usable together with a previously authenticated [`Principal`]. It carries no
/// credential, token or certificate material and is never derived from a
/// request.
#[derive(Clone, PartialEq, Eq)]
pub struct NodeEnrollment {
    principal_id: String,
    node: NodeId,
    incarnation: Incarnation,
}

impl NodeEnrollment {
    /// Build one enrolment binding.
    ///
    /// # Errors
    ///
    /// Returns [`CallerError::InvalidEnrollment`] when the principal identifier is
    /// empty, longer than [`MAX_ENROLLED_PRINCIPAL_BYTES`] or contains a byte
    /// outside the D01 `[A-Za-z0-9_.-]` set.
    pub fn new(
        principal_id: impl Into<String>,
        node: NodeId,
        incarnation: Incarnation,
    ) -> Result<Self, CallerError> {
        let principal_id = principal_id.into();
        if principal_id.is_empty() || principal_id.len() > MAX_ENROLLED_PRINCIPAL_BYTES {
            return Err(CallerError::InvalidEnrollment);
        }
        if !principal_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
        {
            return Err(CallerError::InvalidEnrollment);
        }
        Ok(Self {
            principal_id,
            node,
            incarnation,
        })
    }

    /// The enrolled D01 principal identifier.
    #[must_use]
    pub fn principal_id(&self) -> &str {
        &self.principal_id
    }

    /// The exact node the principal is enrolled for.
    #[must_use]
    pub const fn node(&self) -> NodeId {
        self.node
    }

    /// The exact node incarnation the principal is enrolled for.
    #[must_use]
    pub const fn incarnation(&self) -> Incarnation {
        self.incarnation
    }
}

impl fmt::Debug for NodeEnrollment {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NodeEnrollment")
            .field("principal_id", &"<redacted>")
            .field("node", &self.node)
            .field("incarnation", &self.incarnation)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CallerKind {
    Node {
        node: NodeId,
        incarnation: Incarnation,
    },
    Recovery,
}

/// The sealed proof of who is submitting or reconciling one publication.
///
/// The value is immutable and carries no storage token, pointer image, owner,
/// object key or deadline. Constructing one performs no I/O and grants nothing
/// on its own: admission still compares it with the latest durable grant, the
/// current desired writer and the observed authority record.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PublicationCaller {
    kind: CallerKind,
}

impl PublicationCaller {
    /// Mint the node form from a verified D01 principal and its enrolment.
    ///
    /// The principal must already have been authenticated by D01 admission; a
    /// principal identifier string, a request field or a certificate subject is
    /// never sufficient. The role must be [`ServiceRole::SearchNode`] and the
    /// principal must be the enrolled one.
    ///
    /// # Errors
    ///
    /// Returns [`CallerError::WrongRole`] or [`CallerError::NotEnrolled`].
    pub fn node(principal: &Principal, enrollment: &NodeEnrollment) -> Result<Self, CallerError> {
        if principal.role() != ServiceRole::SearchNode {
            return Err(CallerError::WrongRole);
        }
        if principal.principal_id() != enrollment.principal_id {
            return Err(CallerError::NotEnrolled);
        }
        Ok(Self {
            kind: CallerKind::Node {
                node: enrollment.node,
                incarnation: enrollment.incarnation,
            },
        })
    }

    /// Mint the trusted Coordinator/Authority recovery form.
    ///
    /// Deliberately crate-internal: the only production caller is the trusted
    /// control-plane path (`Coordinator::recover_publication`). This form can
    /// read one exact historical intent, never submit a publication and never
    /// regain write admission.
    pub(crate) fn recovery() -> Self {
        Self {
            kind: CallerKind::Recovery,
        }
    }

    /// The enrolled node/incarnation for the node form, or `None` for recovery.
    #[must_use]
    pub const fn node_identity(&self) -> Option<(NodeId, Incarnation)> {
        match self.kind {
            CallerKind::Node { node, incarnation } => Some((node, incarnation)),
            CallerKind::Recovery => None,
        }
    }

    /// Whether this is the trusted recovery form.
    #[must_use]
    pub const fn is_recovery(&self) -> bool {
        matches!(self.kind, CallerKind::Recovery)
    }
}

impl fmt::Debug for PublicationCaller {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            CallerKind::Node { node, incarnation } => formatter
                .debug_struct("PublicationCaller")
                .field("form", &"node")
                .field("node", &node)
                .field("incarnation", &incarnation)
                .finish(),
            CallerKind::Recovery => formatter
                .debug_struct("PublicationCaller")
                .field("form", &"recovery")
                .finish(),
        }
    }
}
