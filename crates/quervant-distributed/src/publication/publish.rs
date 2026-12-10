//! D04-G2 authorized publication vocabulary and candidate verification.
//!
//! This module is the transport-independent seam between the trusted
//! Coordinator/Authority control plane and the standalone core:
//!
//! * [`PublishError`] is the closed operational failure set of one authorized
//!   publication or reconciliation invocation;
//! * [`PublicationVerifier`] is the trusted, bounded policy used to
//!   independently re-materialize a candidate generation before any authority
//!   metadata is created or any pointer compare-and-swap is submitted.
//!
//! Nothing here authorizes a caller, reads etcd, writes object storage or
//! decides that a publication happened. A verified candidate is only evidence
//! that the immutable generation is materializable; the durable outcome is
//! established exclusively by the D04-G1 reconciliation oracle.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use quervant_core::analysis::AnalyzerRegistry;
use quervant_core::contract::schema::Schema;
use quervant_core::index::{IndexError, IndexLimits};
use quervant_core::remote::{
    RemoteConfig, RemoteGeneration, RemoteKeyPrefix, RemoteTransferConfig, verify_remote_generation,
};
use quervant_objectstore::ObjectStore;

use super::caller::CallerError;
use super::keys::manifest_key;
use super::metadata::MetadataError;
use super::transition::Transition;
use super::types::{CommittedGenerationId, PublicationError, PublicationPointer};
use crate::catalog::LogicalShardId;

/// Why publication admission refused the request.
///
/// The reasons are deliberately coarse categories: each one is decided by
/// comparing the sealed caller, the exact request and the fresh pinned
/// catalog/control anchor with each other. No variant carries a durable record,
/// principal, endpoint or provider detail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdmissionFailure {
    /// This handle holds no valid local leader proof, or the lease expired.
    NotLeader,
    /// The index is not `Provisioned` under the frozen schema/routing binding.
    NotProvisioned,
    /// The desired writer, assignment revision, eligibility or live identity
    /// does not match the admitted grant.
    Assignment,
    /// The latest durable grant is missing, superseded or inconsistent.
    Grant,
    /// The sealed caller is not the admitted node/incarnation.
    Incarnation,
    /// The generation-1 `NORMAL` recovery gate or generation binding is closed,
    /// missing or mismatched.
    Gate,
    /// The observed authority pointer does not match the request revision,
    /// owner, recovery generation, committed base or candidate successor.
    Authority,
}

impl fmt::Display for AdmissionFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NotLeader => "publication admission requires the current leader",
            Self::NotProvisioned => "index is not provisioned under the frozen binding",
            Self::Assignment => "writer assignment no longer matches the admitted grant",
            Self::Grant => "latest durable writer grant is missing or inconsistent",
            Self::Incarnation => "sealed caller is not the admitted node incarnation",
            Self::Gate => "generation-1 normal recovery gate is closed or mismatched",
            Self::Authority => "observed publication authority contradicts the request",
        })
    }
}

/// The closed operational failure set of authorized publication.
///
/// A submitted but unproven outcome is always [`Self::OutcomeUnknown`]; it is
/// never reported as a definite rejection. No variant carries credentials,
/// storage tokens, object keys or raw record bytes.
#[derive(Debug)]
#[non_exhaustive]
pub enum PublishError {
    /// The sealed caller form is not authorized for this operation.
    NotAuthorized(CallerError),
    /// Fresh pinned admission or pointer/request agreement refused the request.
    NotAdmitted(AdmissionFailure),
    /// The independently materialized core candidate is not acceptable.
    Candidate(IndexError),
    /// The immutable metadata contract rejected or could not confirm a record.
    Metadata(MetadataError),
    /// The bounded absolute deadline elapsed.
    Deadline,
    /// The provider or control plane is unavailable.
    Unavailable,
    /// A submission may have applied and no exact proof was obtained.
    OutcomeUnknown,
}

impl fmt::Display for PublishError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAuthorized(error) => write!(formatter, "publication not authorized: {error}"),
            Self::NotAdmitted(reason) => write!(formatter, "publication not admitted: {reason}"),
            Self::Candidate(error) => write!(formatter, "publication candidate rejected: {error}"),
            Self::Metadata(error) => write!(formatter, "publication metadata: {error}"),
            Self::Deadline => formatter.write_str("publication deadline exceeded"),
            Self::Unavailable => formatter.write_str("publication authority unavailable"),
            Self::OutcomeUnknown => formatter.write_str("publication outcome unknown"),
        }
    }
}

impl std::error::Error for PublishError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NotAuthorized(error) => Some(error),
            Self::Candidate(error) => Some(error),
            Self::Metadata(error) => Some(error),
            Self::NotAdmitted(_) | Self::Deadline | Self::Unavailable | Self::OutcomeUnknown => {
                None
            }
        }
    }
}

/// Map one D04-G1 metadata failure, preserving its exact distinction.
pub(crate) fn map_metadata(error: MetadataError) -> PublishError {
    match error {
        MetadataError::Deadline => PublishError::Deadline,
        MetadataError::Unavailable(_) => PublishError::Unavailable,
        MetadataError::OutcomeUnknown(_) => PublishError::OutcomeUnknown,
        other => PublishError::Metadata(other),
    }
}

/// Map one D04-G1 metadata failure observed strictly *after* a submission.
///
/// Structural evidence stays definitive: a malformed or contradictory
/// authoritative image, an identity conflict or an unusable provider contract
/// cannot be caused by the published replacement. Transport, deadline and
/// absent-observation failures can: the replacement may already have applied,
/// so they are reported as an unknown outcome instead of a rejection.
pub(crate) fn map_submitted_metadata(error: MetadataError) -> PublishError {
    match error {
        MetadataError::InvalidInput
        | MetadataError::UnsupportedFormat
        | MetadataError::RecordTooLarge
        | MetadataError::CorruptRecord
        | MetadataError::WrongShard
        | MetadataError::IdentityConflict
        | MetadataError::InconsistentAuthority
        | MetadataError::UnsupportedStore => PublishError::Metadata(error),
        MetadataError::MissingAuthority
        | MetadataError::MissingMetadata
        | MetadataError::Rejected(_)
        | MetadataError::Unavailable(_)
        | MetadataError::Deadline
        | MetadataError::OutcomeUnknown(_) => PublishError::OutcomeUnknown,
    }
}

/// Map one already-validated structural publication failure.
///
/// Every path that reaches this helper first compared the exact request with the
/// observed authority record, so the failure is an admission rejection rather
/// than a corrupt image or a provider failure.
pub(crate) fn map_publication(_error: PublicationError) -> PublishError {
    PublishError::NotAdmitted(AdmissionFailure::Authority)
}

/// Reduce a pure transition to the exact checked successor.
pub(crate) fn checked_successor(
    transition: Transition,
) -> Result<PublicationPointer, PublishError> {
    match transition {
        Transition::Changed(pointer) => Ok(pointer),
        // Publication has no structural replay: an exactly repeated candidate is
        // handled by read-only reconciliation, never by a silent no-op.
        Transition::Unchanged => Err(PublishError::NotAdmitted(AdmissionFailure::Authority)),
    }
}

/// Trusted, bounded policy for independent candidate verification.
///
/// The workspace root, transfer policy, index limits and analyzer registry are
/// supplied by the Authority operator, never by a publishing node. The value
/// carries no credential; the qualified ObjectStore is supplied separately.
#[derive(Clone, Debug)]
pub struct PublicationVerifier {
    workspace_root: PathBuf,
    transfer: RemoteTransferConfig,
    limits: IndexLimits,
}

impl PublicationVerifier {
    /// Build the default bounded verifier rooted at a private workspace.
    #[must_use]
    pub fn new(workspace_root: impl Into<PathBuf>) -> Self {
        Self {
            workspace_root: workspace_root.into(),
            transfer: RemoteTransferConfig::default(),
            limits: IndexLimits::default(),
        }
    }

    /// Replace the bounded transfer policy.
    #[must_use]
    pub fn with_transfer(mut self, transfer: RemoteTransferConfig) -> Self {
        self.transfer = transfer;
        self
    }

    /// Replace the bounded index limits.
    #[must_use]
    pub fn with_limits(mut self, limits: IndexLimits) -> Self {
        self.limits = limits;
        self
    }

    /// The disposable private workspace root.
    #[must_use]
    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root
    }

    /// The bounded core [`RemoteConfig`] for one shard's canonical data prefix.
    fn remote_config(&self, shard: LogicalShardId) -> Result<RemoteConfig, PublishError> {
        let prefix = canonical_data_prefix(shard)?;
        Ok(RemoteConfig::new(prefix, self.workspace_root.clone()).with_transfer(self.transfer))
    }
}

/// The canonical core data prefix of one logical shard: `<shard root>/data`.
///
/// The prefix is derived only from the validated shard identity, so a publishing
/// node can never redirect verification to another shard, index or bucket
/// namespace.
///
/// # Errors
///
/// Returns [`PublishError::Candidate`] when the derived prefix is not a valid
/// object-key namespace.
pub fn canonical_data_prefix(shard: LogicalShardId) -> Result<RemoteKeyPrefix, PublishError> {
    let text = format!(
        "quervant/v1/clusters/{}/indexes/{}/shards/{:08x}/data",
        shard.cluster(),
        shard.index(),
        shard.shard()
    );
    RemoteKeyPrefix::parse(text).map_err(PublishError::Candidate)
}

/// Independently verify that `candidate` is materializable from `store`.
///
/// The candidate manifest key derived by core under the canonical data prefix
/// must equal the canonical publication manifest key. The core verifier then
/// bounds and re-materializes the exact generation under a single trust-supplied
/// policy; a missing, corrupt, oversized, wrong-schema or incomplete manifest or
/// dependency fails here, before any metadata create or compare-and-swap.
///
/// # Errors
///
/// Returns [`PublishError::Candidate`] for any verification failure, and
/// [`PublishError::NotAdmitted`] for a structurally invalid candidate identity.
pub(crate) async fn verify_candidate<S: ObjectStore + 'static>(
    verifier: &PublicationVerifier,
    store: Arc<S>,
    shard: LogicalShardId,
    schema: Schema,
    candidate: RemoteGeneration,
) -> Result<(), PublishError> {
    let config = verifier.remote_config(shard)?;
    let generation = CommittedGenerationId::new(candidate.generation())
        .map_err(|_| PublishError::NotAdmitted(AdmissionFailure::Authority))?;
    let canonical =
        manifest_key(shard, generation, candidate.manifest()).map_err(map_publication)?;
    let logical = candidate.manifest_key().map_err(PublishError::Candidate)?;
    let core_key = config
        .prefix()
        .object_key(logical.as_str())
        .map_err(PublishError::Candidate)?;
    if core_key.as_str() != canonical.as_str() {
        return Err(PublishError::Candidate(IndexError::InvalidConfiguration {
            detail: "candidate manifest path is not the canonical shard path".to_owned(),
        }));
    }
    verify_remote_generation(
        store,
        config,
        schema,
        AnalyzerRegistry::builtin(),
        verifier.limits.clone(),
        candidate,
    )
    .await
    .map_err(PublishError::Candidate)
}
