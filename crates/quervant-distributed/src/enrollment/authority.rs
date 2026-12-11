//! Sealed D05 caller issuance from an already authenticated D01 peer.
//!
//! The authority accepts only the crate-private [`AuthenticatedPeer`] produced
//! by D01 leaf authentication. It re-reads the exact QENR tuple and current D03
//! membership before constructing the crate-private [`NodeEnrollment`] and
//! [`PublicationCaller::node`] values. A historical observation never mints a
//! caller or any current-admission token.

use crate::control::backend::ControlBackend;
use crate::control::store::Store;
use crate::control::{ControlError, CoordinatorProof, Incarnation, LeaderProof, NodeId};
use crate::publication::{CallerError, NodeEnrollment, PublicationCaller};
use crate::service::ServiceRole;
use crate::service::admission::AuthenticatedPeer;

use super::EnrollmentError;
use super::config::{EnrollmentConfig, EnrollmentPeer};
use super::store::{
    BindOutcome, DenialOutcome, EnrollmentObservation, HistoricalBinding, current_observation,
    historical_binding,
};

/// One operation-scoped trusted enrolment authority.
pub(crate) struct EnrollmentAuthority<'a> {
    config: &'a EnrollmentConfig,
}

impl<'a> EnrollmentAuthority<'a> {
    pub(crate) const fn new(config: &'a EnrollmentConfig) -> Self {
        Self { config }
    }

    /// Resolve one already authenticated D01 peer to its immutable configured
    /// entry. The principal, fingerprint and role must all match exactly.
    fn peer(&self, authenticated: &AuthenticatedPeer) -> Result<&EnrollmentPeer, EnrollmentError> {
        if authenticated.principal().role() != ServiceRole::SearchNode {
            return Err(EnrollmentError::WrongRole);
        }
        let peer = self
            .config
            .peer_for_fingerprint(
                authenticated.fingerprint(),
                authenticated.principal().principal_id(),
            )
            .ok_or(EnrollmentError::UnknownPeer)?;
        if peer.binding().role() != ServiceRole::SearchNode {
            return Err(EnrollmentError::WrongRole);
        }
        Ok(peer)
    }

    /// Return the exact synthetic binding tuple for one configured peer.
    pub(crate) fn binding(
        &self,
        peer: &EnrollmentPeer,
    ) -> Result<super::EnrollmentBinding, EnrollmentError> {
        super::EnrollmentBinding::new(
            self.config.cluster_id(),
            self.config.native(),
            peer.node(),
            peer.incarnation(),
            peer.binding().role(),
            peer.binding().principal_id(),
            *peer.binding().fingerprint(),
        )
        .map_err(EnrollmentError::Control)
    }

    /// Mint the sealed node publication caller only after a fresh exact QENR
    /// tuple and current membership/leadership proof.
    // Reserved for D05-E transport wiring; external API consumers cannot call
    // this and no production transport exists in D05-A.
    #[allow(dead_code)]
    pub(crate) async fn current_caller<B: ControlBackend>(
        &self,
        authenticated: &AuthenticatedPeer,
        store: &mut Store<B>,
        proof: &CoordinatorProof,
        deadline: tokio::time::Instant,
    ) -> Result<PublicationCaller, EnrollmentError> {
        proof.check().map_err(map_control)?;
        let read_deadline = proof.read_deadline(deadline).map_err(map_control)?;
        let peer = self.peer(authenticated)?;
        let observation = current_observation(
            store,
            read_deadline,
            self.config,
            peer.node(),
            peer.incarnation(),
            proof.snapshot(),
        )
        .await
        .map_err(map_control)?;
        let binding = match observation {
            EnrollmentObservation::Current(binding) => binding,
            EnrollmentObservation::Historical(_) => return Err(EnrollmentError::NotCurrent),
        };
        if !binding.is_same(&self.binding(peer)?) {
            return Err(EnrollmentError::Corrupt);
        }
        let enrollment = NodeEnrollment::new(
            peer.binding().principal_id(),
            binding.node(),
            binding.incarnation(),
        )
        .map_err(|_| EnrollmentError::Corrupt)?;
        // The original owner's proof must still be live at the instant the
        // sealed caller is issued; the exact tuple and membership reads are
        // not a substitute for that ownership check.
        crate::control::backend::check_deadline(read_deadline).map_err(map_control)?;
        proof.check().map_err(map_control)?;
        PublicationCaller::node(authenticated.principal(), &enrollment).map_err(map_caller)
    }

    /// Observe one exact historical binding for read-only D04 reconciliation.
    ///
    /// This never mints a `NodeEnrollment` or `PublicationCaller`, and never
    /// checks current membership. Callers must still verify the exact persisted
    /// intent and original owner before reading history.
    // Reserved for D04 historical reconciliation wiring; no production caller
    // exists in D05-A.
    #[allow(dead_code)]
    pub(crate) async fn historical<B: ControlBackend>(
        &self,
        authenticated: &AuthenticatedPeer,
        store: &mut Store<B>,
        deadline: tokio::time::Instant,
    ) -> Result<HistoricalBinding, EnrollmentError> {
        let peer = self.peer(authenticated)?;
        let binding = historical_binding(
            store,
            deadline,
            self.config,
            peer.node(),
            peer.incarnation(),
        )
        .await
        .map_err(map_control)?;
        if !binding.binding().is_same(&self.binding(peer)?) {
            return Err(EnrollmentError::Corrupt);
        }
        Ok(binding)
    }

    /// Issue one exact binding after the trusted local Coordinator validates
    /// the immutable configuration and current membership.
    pub(crate) async fn bind<B: ControlBackend>(
        &self,
        store: &mut Store<B>,
        deadline: tokio::time::Instant,
        snapshot: &crate::control::store::Snapshot,
        owner: &LeaderProof<'_>,
        node: NodeId,
        incarnation: Incarnation,
    ) -> Result<BindOutcome, EnrollmentError> {
        super::store::bind_enrollment(
            store,
            deadline,
            self.config,
            snapshot,
            owner,
            node,
            incarnation,
        )
        .await
        .map_err(EnrollmentError::from)
    }

    /// Issue one exact denial after the trusted local Coordinator validates the
    /// immutable configuration and exact durable binding.
    pub(crate) async fn deny<B: ControlBackend>(
        &self,
        store: &mut Store<B>,
        deadline: tokio::time::Instant,
        snapshot: &crate::control::store::Snapshot,
        owner: &LeaderProof<'_>,
        node: NodeId,
        incarnation: Incarnation,
    ) -> Result<DenialOutcome, EnrollmentError> {
        super::store::deny_enrollment(
            store,
            deadline,
            self.config,
            snapshot,
            owner,
            node,
            incarnation,
        )
        .await
        .map_err(EnrollmentError::from)
    }

    /// Create the counter at an already admitted fresh snapshot.
    pub(crate) async fn bootstrap_in<B: ControlBackend>(
        &self,
        store: &mut Store<B>,
        deadline: tokio::time::Instant,
        snapshot: &crate::control::store::Snapshot,
        owner: &LeaderProof<'_>,
    ) -> Result<super::store::BootstrapOutcome, EnrollmentError> {
        super::store::bootstrap_enrollment_in(store, deadline, self.config, snapshot, owner)
            .await
            .map_err(EnrollmentError::from)
    }
}

fn map_control(error: ControlError) -> EnrollmentError {
    match error {
        ControlError::NotFound => EnrollmentError::NotBound,
        other => EnrollmentError::from(other),
    }
}

fn map_caller(error: CallerError) -> EnrollmentError {
    match error {
        CallerError::WrongRole => EnrollmentError::WrongRole,
        CallerError::NotEnrolled | CallerError::InvalidEnrollment => EnrollmentError::UnknownPeer,
        CallerError::NotANode => EnrollmentError::Corrupt,
    }
}
