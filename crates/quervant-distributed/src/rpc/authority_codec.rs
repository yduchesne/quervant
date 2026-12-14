//! Mapping and independent validation for the separate Authority v1 wire.
//!
//! The server builds every reply echo from E's returned typed outcome. The
//! client re-validates every echoed field and the closed outcome; unknown enum
//! tags, missing oneofs, zero identifiers and inconsistent descriptors fail
//! closed as a protocol violation and never become a confirmed result.

use prost::Message;
use quervant_core::index::IndexError;
use quervant_core::remote::{RemoteBaseGeneration, RemoteGeneration};
use quervant_objectstore::{ContentDescriptor, ContentDigest};

use crate::catalog::{ClusterId, IndexId, LogicalShardId, RoutingTopology};
use crate::publication::{
    AdmissionFailure, CallerError, CommittedGeneration, CommittedGenerationId, GrantId,
    MetadataError, PointerRevision, PublicationId, PublicationIntent, PublishAttempt, PublishError,
    ReconcileOutcome, RecoveryGeneration,
};
use crate::service::application::{ApplicationOutcome, PublicationCallResult};
use crate::service::{
    ApplicationMethod, ErrorCode, HeaderInput, PROTOCOL_V1, RequestId, ServiceError,
};

use super::authority_wire as wire;
use super::client::{CallError, ProtocolViolation};

const SHA256_V1_TAG: u32 = 1;

fn violation() -> CallError {
    CallError::ProtocolViolation(ProtocolViolation::Reply)
}

fn wire_invalid(request_id: Option<RequestId>) -> ServiceError {
    ServiceError::new(ErrorCode::InvalidRequest, request_id)
}

pub(crate) fn header_from_wire(header: wire::CallHeader) -> HeaderInput {
    HeaderInput {
        request_id: header.request_id,
        supported_versions: header.supported_versions,
        required_capabilities: header.required_capabilities,
        optional_capabilities: header.optional_capabilities,
        timeout_ms: header.timeout_ms,
    }
}

pub(crate) fn header_to_wire(header: &HeaderInput) -> wire::CallHeader {
    wire::CallHeader {
        request_id: header.request_id.clone(),
        supported_versions: header.supported_versions.clone(),
        required_capabilities: header.required_capabilities.clone(),
        optional_capabilities: header.optional_capabilities.clone(),
        timeout_ms: header.timeout_ms,
    }
}

fn descriptor_to_wire(descriptor: ContentDescriptor) -> wire::Descriptor {
    wire::Descriptor {
        algorithm: SHA256_V1_TAG,
        length: descriptor.length,
        digest: descriptor.digest.as_bytes().to_vec(),
    }
}

fn descriptor_from_wire(
    descriptor: &wire::Descriptor,
    request_id: Option<RequestId>,
) -> Result<ContentDescriptor, ServiceError> {
    if descriptor.algorithm != SHA256_V1_TAG || descriptor.length == 0 {
        return Err(wire_invalid(request_id));
    }
    let digest: [u8; 32] = descriptor
        .digest
        .as_slice()
        .try_into()
        .map_err(|_| wire_invalid(request_id))?;
    Ok(ContentDescriptor::new(
        descriptor.length,
        ContentDigest::from_sha256_v1_bytes(digest),
    ))
}

fn remote_generation_to_wire(generation: &RemoteGeneration) -> wire::RemoteGeneration {
    wire::RemoteGeneration {
        generation: generation.generation(),
        manifest: Some(descriptor_to_wire(generation.manifest())),
    }
}

fn remote_generation_from_wire(
    generation: &wire::RemoteGeneration,
    request_id: Option<RequestId>,
) -> Result<RemoteGeneration, ServiceError> {
    let manifest = generation
        .manifest
        .as_ref()
        .ok_or_else(|| wire_invalid(request_id))?;
    let manifest = descriptor_from_wire(manifest, request_id)?;
    RemoteGeneration::new(generation.generation, manifest).map_err(|_| wire_invalid(request_id))
}

fn shard_to_wire(shard: LogicalShardId) -> wire::ShardIdentity {
    wire::ShardIdentity {
        cluster: shard.cluster().as_bytes().to_vec(),
        index: shard.index().get(),
        shard: shard.shard(),
    }
}

fn shard_from_wire(
    shard: &wire::ShardIdentity,
    request_id: Option<RequestId>,
) -> Result<LogicalShardId, ServiceError> {
    let cluster: [u8; 16] = shard
        .cluster
        .as_slice()
        .try_into()
        .map_err(|_| wire_invalid(request_id))?;
    let cluster = ClusterId::from_bytes(cluster).map_err(|_| wire_invalid(request_id))?;
    let index = IndexId::new(shard.index).map_err(|_| wire_invalid(request_id))?;
    let count = shard
        .shard
        .checked_add(1)
        .ok_or_else(|| wire_invalid(request_id))?;
    let topology = RoutingTopology::new(count).map_err(|_| wire_invalid(request_id))?;
    topology
        .shard(cluster, index, shard.shard)
        .map_err(|_| wire_invalid(request_id))
}

pub(crate) fn attempt_to_wire(attempt: &PublishAttempt) -> wire::PublishAttempt {
    let base = match attempt.base() {
        RemoteBaseGeneration::Empty => wire::BaseGeneration {
            kind: Some(wire::base_generation::Kind::Empty(wire::EmptyBase {})),
        },
        RemoteBaseGeneration::Committed(committed) => wire::BaseGeneration {
            kind: Some(wire::base_generation::Kind::Committed(
                remote_generation_to_wire(committed),
            )),
        },
    };
    wire::PublishAttempt {
        shard: Some(shard_to_wire(attempt.shard())),
        recovery_generation: attempt.recovery_generation().get(),
        grant_id: attempt.grant_id().as_bytes().to_vec(),
        expected_revision: attempt.expected_revision().get(),
        base: Some(base),
        candidate: Some(remote_generation_to_wire(attempt.candidate())),
        publication_id: attempt.publication_id().as_bytes().to_vec(),
    }
}

pub(crate) fn attempt_from_wire(
    attempt: &wire::PublishAttempt,
    request_id: Option<RequestId>,
) -> Result<PublishAttempt, ServiceError> {
    let shard_wire = attempt
        .shard
        .as_ref()
        .ok_or_else(|| wire_invalid(request_id))?;
    let shard = shard_from_wire(shard_wire, request_id)?;
    let recovery_generation = RecoveryGeneration::new(attempt.recovery_generation)
        .map_err(|_| wire_invalid(request_id))?;
    let grant: [u8; 16] = attempt
        .grant_id
        .as_slice()
        .try_into()
        .map_err(|_| wire_invalid(request_id))?;
    let grant_id = GrantId::from_bytes(grant).map_err(|_| wire_invalid(request_id))?;
    let expected_revision =
        PointerRevision::new(attempt.expected_revision).map_err(|_| wire_invalid(request_id))?;
    let base_wire = attempt
        .base
        .as_ref()
        .ok_or_else(|| wire_invalid(request_id))?;
    let base = match base_wire.kind.as_ref() {
        Some(wire::base_generation::Kind::Empty(_)) => RemoteBaseGeneration::Empty,
        Some(wire::base_generation::Kind::Committed(committed)) => {
            RemoteBaseGeneration::Committed(remote_generation_from_wire(committed, request_id)?)
        }
        None => return Err(wire_invalid(request_id)),
    };
    let candidate_wire = attempt
        .candidate
        .as_ref()
        .ok_or_else(|| wire_invalid(request_id))?;
    let candidate = remote_generation_from_wire(candidate_wire, request_id)?;
    let publication: [u8; 16] = attempt
        .publication_id
        .as_slice()
        .try_into()
        .map_err(|_| wire_invalid(request_id))?;
    let publication_id =
        PublicationId::from_bytes(publication).map_err(|_| wire_invalid(request_id))?;
    PublishAttempt::new(
        shard,
        recovery_generation,
        grant_id,
        expected_revision,
        base,
        candidate,
        publication_id,
    )
    .map_err(|_| wire_invalid(request_id))
}

pub(crate) fn shard_to_wire_public(shard: LogicalShardId) -> wire::ShardIdentity {
    shard_to_wire(shard)
}

pub(crate) fn shard_from_reconcile_wire(
    shard: &wire::ShardIdentity,
    request_id: Option<RequestId>,
) -> Result<LogicalShardId, ServiceError> {
    shard_from_wire(shard, request_id)
}

pub(crate) fn method_to_wire(method: ApplicationMethod) -> wire::AuthorityMethod {
    match method {
        ApplicationMethod::PublishGeneration => wire::AuthorityMethod::PublishGeneration,
        ApplicationMethod::ReconcilePublication => wire::AuthorityMethod::ReconcilePublication,
    }
}

fn method_from_wire(value: i32) -> Result<ApplicationMethod, CallError> {
    match wire::AuthorityMethod::try_from(value).map_err(|_| violation())? {
        wire::AuthorityMethod::PublishGeneration => Ok(ApplicationMethod::PublishGeneration),
        wire::AuthorityMethod::ReconcilePublication => Ok(ApplicationMethod::ReconcilePublication),
        wire::AuthorityMethod::Unspecified => Err(violation()),
    }
}

fn committed_generation_to_wire(committed: CommittedGeneration) -> wire::CommittedGeneration {
    wire::CommittedGeneration {
        generation: committed.generation().get(),
        manifest: Some(descriptor_to_wire(committed.manifest())),
        publication_id: committed.publication_id().as_bytes().to_vec(),
        intent: Some(descriptor_to_wire(committed.intent())),
    }
}

fn committed_generation_from_wire(
    committed: &wire::CommittedGeneration,
) -> Result<CommittedGeneration, CallError> {
    let generation = CommittedGenerationId::new(committed.generation).map_err(|_| violation())?;
    let manifest = committed.manifest.as_ref().ok_or_else(violation)?;
    let manifest = descriptor_from_wire(manifest, None).map_err(|_| violation())?;
    let publication: [u8; 16] = committed
        .publication_id
        .as_slice()
        .try_into()
        .map_err(|_| violation())?;
    let publication_id = PublicationId::from_bytes(publication).map_err(|_| violation())?;
    let intent = committed.intent.as_ref().ok_or_else(violation)?;
    let intent = descriptor_from_wire(intent, None).map_err(|_| violation())?;
    CommittedGeneration::new(generation, manifest, publication_id, intent).map_err(|_| violation())
}

fn outcome_to_wire(outcome: ReconcileOutcome) -> wire::ReconcileOutcome {
    let outcome = match outcome {
        ReconcileOutcome::CommittedCurrent => {
            wire::reconcile_outcome::Outcome::CommittedCurrent(wire::OutcomeCommittedCurrent {})
        }
        ReconcileOutcome::CommittedHistorical => {
            wire::reconcile_outcome::Outcome::CommittedHistorical(
                wire::OutcomeCommittedHistorical {},
            )
        }
        ReconcileOutcome::Conflict { winner } => {
            wire::reconcile_outcome::Outcome::Conflict(wire::OutcomeConflict {
                winner: Some(committed_generation_to_wire(winner)),
            })
        }
        ReconcileOutcome::Rejected => {
            wire::reconcile_outcome::Outcome::Rejected(wire::OutcomeRejected {})
        }
        ReconcileOutcome::OutcomeUnknown => {
            wire::reconcile_outcome::Outcome::OutcomeUnknown(wire::OutcomeUnknown {})
        }
    };
    wire::ReconcileOutcome {
        outcome: Some(outcome),
    }
}

fn outcome_from_wire(outcome: &wire::ReconcileOutcome) -> Result<ReconcileOutcome, CallError> {
    match outcome.outcome.as_ref().ok_or_else(violation)? {
        wire::reconcile_outcome::Outcome::CommittedCurrent(_) => {
            Ok(ReconcileOutcome::CommittedCurrent)
        }
        wire::reconcile_outcome::Outcome::CommittedHistorical(_) => {
            Ok(ReconcileOutcome::CommittedHistorical)
        }
        wire::reconcile_outcome::Outcome::Conflict(conflict) => {
            let winner = conflict.winner.as_ref().ok_or_else(violation)?;
            Ok(ReconcileOutcome::Conflict {
                winner: committed_generation_from_wire(winner)?,
            })
        }
        wire::reconcile_outcome::Outcome::Rejected(_) => Ok(ReconcileOutcome::Rejected),
        wire::reconcile_outcome::Outcome::OutcomeUnknown(_) => Ok(ReconcileOutcome::OutcomeUnknown),
    }
}

fn caller_error_to_wire(error: CallerError) -> wire::CallerErrorCategory {
    match error {
        CallerError::InvalidEnrollment => wire::CallerErrorCategory::CallerErrorInvalidEnrollment,
        CallerError::WrongRole => wire::CallerErrorCategory::CallerErrorWrongRole,
        CallerError::NotEnrolled => wire::CallerErrorCategory::CallerErrorNotEnrolled,
        CallerError::NotANode => wire::CallerErrorCategory::CallerErrorNotANode,
    }
}

fn caller_error_from_wire(value: i32) -> Result<CallerError, CallError> {
    match wire::CallerErrorCategory::try_from(value).map_err(|_| violation())? {
        wire::CallerErrorCategory::CallerErrorInvalidEnrollment => {
            Ok(CallerError::InvalidEnrollment)
        }
        wire::CallerErrorCategory::CallerErrorWrongRole => Ok(CallerError::WrongRole),
        wire::CallerErrorCategory::CallerErrorNotEnrolled => Ok(CallerError::NotEnrolled),
        wire::CallerErrorCategory::CallerErrorNotANode => Ok(CallerError::NotANode),
        wire::CallerErrorCategory::CallerErrorUnspecified => Err(violation()),
    }
}

fn admission_to_wire(failure: AdmissionFailure) -> wire::AdmissionFailureCategory {
    match failure {
        AdmissionFailure::NotLeader => wire::AdmissionFailureCategory::AdmissionFailureNotLeader,
        AdmissionFailure::NotProvisioned => {
            wire::AdmissionFailureCategory::AdmissionFailureNotProvisioned
        }
        AdmissionFailure::Assignment => wire::AdmissionFailureCategory::AdmissionFailureAssignment,
        AdmissionFailure::Grant => wire::AdmissionFailureCategory::AdmissionFailureGrant,
        AdmissionFailure::Incarnation => {
            wire::AdmissionFailureCategory::AdmissionFailureIncarnation
        }
        AdmissionFailure::Gate => wire::AdmissionFailureCategory::AdmissionFailureGate,
        AdmissionFailure::Authority => wire::AdmissionFailureCategory::AdmissionFailureAuthority,
    }
}

fn admission_from_wire(value: i32) -> Result<AdmissionFailure, CallError> {
    match wire::AdmissionFailureCategory::try_from(value).map_err(|_| violation())? {
        wire::AdmissionFailureCategory::AdmissionFailureNotLeader => {
            Ok(AdmissionFailure::NotLeader)
        }
        wire::AdmissionFailureCategory::AdmissionFailureNotProvisioned => {
            Ok(AdmissionFailure::NotProvisioned)
        }
        wire::AdmissionFailureCategory::AdmissionFailureAssignment => {
            Ok(AdmissionFailure::Assignment)
        }
        wire::AdmissionFailureCategory::AdmissionFailureGrant => Ok(AdmissionFailure::Grant),
        wire::AdmissionFailureCategory::AdmissionFailureIncarnation => {
            Ok(AdmissionFailure::Incarnation)
        }
        wire::AdmissionFailureCategory::AdmissionFailureGate => Ok(AdmissionFailure::Gate),
        wire::AdmissionFailureCategory::AdmissionFailureAuthority => {
            Ok(AdmissionFailure::Authority)
        }
        wire::AdmissionFailureCategory::AdmissionFailureUnspecified => Err(violation()),
    }
}

fn metadata_to_wire(error: &MetadataError) -> wire::MetadataFailureCategory {
    use wire::MetadataFailureCategory as M;
    match error {
        MetadataError::InvalidInput => M::MetadataFailureInvalidInput,
        MetadataError::UnsupportedFormat => M::MetadataFailureUnsupportedFormat,
        MetadataError::RecordTooLarge => M::MetadataFailureRecordTooLarge,
        MetadataError::CorruptRecord => M::MetadataFailureCorruptRecord,
        MetadataError::WrongShard => M::MetadataFailureWrongShard,
        MetadataError::IdentityConflict => M::MetadataFailureIdentityConflict,
        MetadataError::MissingAuthority => M::MetadataFailureMissingAuthority,
        MetadataError::MissingMetadata => M::MetadataFailureMissingMetadata,
        MetadataError::InconsistentAuthority => M::MetadataFailureInconsistentAuthority,
        MetadataError::UnsupportedStore => M::MetadataFailureUnsupportedStore,
        MetadataError::Rejected(_) => M::MetadataFailureRejected,
        MetadataError::Unavailable(_) => M::MetadataFailureUnavailable,
        MetadataError::Deadline => M::MetadataFailureDeadline,
        MetadataError::OutcomeUnknown(_) => M::MetadataFailureOutcomeUnknown,
    }
}

fn metadata_from_wire(value: i32) -> Result<MetadataError, CallError> {
    use quervant_objectstore::ObjectStoreError;
    use wire::MetadataFailureCategory as M;
    let category = M::try_from(value).map_err(|_| violation())?;
    Ok(match category {
        M::MetadataFailureInvalidInput => MetadataError::InvalidInput,
        M::MetadataFailureUnsupportedFormat => MetadataError::UnsupportedFormat,
        M::MetadataFailureRecordTooLarge => MetadataError::RecordTooLarge,
        M::MetadataFailureCorruptRecord => MetadataError::CorruptRecord,
        M::MetadataFailureWrongShard => MetadataError::WrongShard,
        M::MetadataFailureIdentityConflict => MetadataError::IdentityConflict,
        M::MetadataFailureMissingAuthority => MetadataError::MissingAuthority,
        M::MetadataFailureMissingMetadata => MetadataError::MissingMetadata,
        M::MetadataFailureInconsistentAuthority => MetadataError::InconsistentAuthority,
        M::MetadataFailureUnsupportedStore => MetadataError::UnsupportedStore,
        M::MetadataFailureRejected => MetadataError::Rejected(ObjectStoreError::Backend {
            detail: "remote publication rejection".to_owned(),
        }),
        M::MetadataFailureUnavailable => MetadataError::Unavailable(ObjectStoreError::Backend {
            detail: "remote publication unavailable".to_owned(),
        }),
        M::MetadataFailureDeadline => MetadataError::Deadline,
        M::MetadataFailureOutcomeUnknown => MetadataError::OutcomeUnknown(None),
        M::MetadataFailureUnspecified => return Err(violation()),
    })
}

fn publish_error_to_wire(error: &PublishError) -> wire::PublishFailure {
    let failure = match error {
        PublishError::NotAuthorized(caller) => {
            wire::publish_failure::Failure::NotAuthorized(wire::CallerFailure {
                category: caller_error_to_wire(*caller) as i32,
            })
        }
        PublishError::NotAdmitted(admission) => {
            wire::publish_failure::Failure::NotAdmitted(wire::AdmissionFailure {
                category: admission_to_wire(*admission) as i32,
            })
        }
        PublishError::Candidate(_) => {
            wire::publish_failure::Failure::Candidate(wire::CandidateFailure {})
        }
        PublishError::Metadata(metadata) => {
            wire::publish_failure::Failure::Metadata(wire::MetadataFailure {
                category: metadata_to_wire(metadata) as i32,
            })
        }
        PublishError::Deadline => {
            wire::publish_failure::Failure::Deadline(wire::FailureDeadline {})
        }
        PublishError::Unavailable => {
            wire::publish_failure::Failure::Unavailable(wire::FailureUnavailable {})
        }
        PublishError::OutcomeUnknown => {
            wire::publish_failure::Failure::OutcomeUnknown(wire::FailureOutcomeUnknown {})
        }
    };
    wire::PublishFailure {
        failure: Some(failure),
    }
}

fn publish_error_from_wire(failure: &wire::PublishFailure) -> Result<PublishError, CallError> {
    match failure.failure.as_ref().ok_or_else(violation)? {
        wire::publish_failure::Failure::NotAuthorized(caller) => Ok(PublishError::NotAuthorized(
            caller_error_from_wire(caller.category)?,
        )),
        wire::publish_failure::Failure::NotAdmitted(admission) => Ok(PublishError::NotAdmitted(
            admission_from_wire(admission.category)?,
        )),
        wire::publish_failure::Failure::Candidate(_) => {
            Ok(PublishError::Candidate(IndexError::InvalidConfiguration {
                detail: "remote candidate verification failed".to_owned(),
            }))
        }
        wire::publish_failure::Failure::Metadata(metadata) => Ok(PublishError::Metadata(
            metadata_from_wire(metadata.category)?,
        )),
        wire::publish_failure::Failure::Deadline(_) => Ok(PublishError::Deadline),
        wire::publish_failure::Failure::Unavailable(_) => Ok(PublishError::Unavailable),
        wire::publish_failure::Failure::OutcomeUnknown(_) => Ok(PublishError::OutcomeUnknown),
    }
}

pub(crate) fn result_to_wire(
    result: &PublicationCallResult,
    method: ApplicationMethod,
) -> Result<wire::PublicationResult, ServiceError> {
    let kind = match result {
        PublicationCallResult::Completed(outcome) => {
            wire::publication_result::Kind::Completed(outcome_to_wire(*outcome))
        }
        PublicationCallResult::Failed(error) => {
            wire::publication_result::Kind::Failed(publish_error_to_wire(error))
        }
        PublicationCallResult::Cancelled => {
            if method == ApplicationMethod::PublishGeneration {
                return Err(ServiceError::early(ErrorCode::Internal));
            }
            wire::publication_result::Kind::Cancelled(wire::OutcomeCancelled {})
        }
    };
    Ok(wire::PublicationResult { kind: Some(kind) })
}

fn result_from_wire(
    result: &wire::PublicationResult,
    method: ApplicationMethod,
) -> Result<PublicationCallResult, CallError> {
    match result.kind.as_ref().ok_or_else(violation)? {
        wire::publication_result::Kind::Completed(outcome) => Ok(PublicationCallResult::Completed(
            outcome_from_wire(outcome)?,
        )),
        wire::publication_result::Kind::Failed(failure) => Ok(PublicationCallResult::Failed(
            publish_error_from_wire(failure)?,
        )),
        wire::publication_result::Kind::Cancelled(_) => {
            if method == ApplicationMethod::ReconcilePublication {
                Ok(PublicationCallResult::Cancelled)
            } else {
                Err(violation())
            }
        }
    }
}

/// Builds a complete reply from E's returned typed outcome.
///
/// The echo is always serialized from the typed attempt or canonical intent,
/// never from unchecked request bytes.
pub(crate) fn reply_from_outcome(
    outcome: &ApplicationOutcome,
    selected_version: u32,
) -> Result<wire::PublicationReply, ServiceError> {
    let (method, request_id, capability, echo, result) = match outcome {
        ApplicationOutcome::Publish {
            request_id,
            capability,
            attempt,
            result,
        } => (
            ApplicationMethod::PublishGeneration,
            *request_id,
            *capability,
            wire::publication_reply::Echo::Attempt(attempt_to_wire(attempt)),
            result,
        ),
        ApplicationOutcome::Reconcile {
            request_id,
            capability,
            intent,
            result,
        } => {
            let bytes = intent
                .encode()
                .map_err(|_| ServiceError::early(ErrorCode::Internal))?;
            (
                ApplicationMethod::ReconcilePublication,
                *request_id,
                *capability,
                wire::publication_reply::Echo::CanonicalIntent(bytes),
                result,
            )
        }
    };
    if capability != method.required_capability() {
        return Err(ServiceError::early(ErrorCode::Internal));
    }
    let result = result_to_wire(result, method)?;
    Ok(wire::PublicationReply {
        request_id: request_id.as_bytes().to_vec(),
        selected_version,
        method: method_to_wire(method) as i32,
        capability,
        echo: Some(echo),
        result: Some(result),
    })
}

/// Independently validates every echoed field and maps a valid reply back to
/// the typed application outcome.
pub(crate) fn outcome_from_reply(
    reply: wire::PublicationReply,
    expected_method: ApplicationMethod,
    expected_request_id: RequestId,
    expected_capability: u32,
    expected_attempt: Option<&PublishAttempt>,
    expected_intent: Option<&PublicationIntent>,
) -> Result<ApplicationOutcome, CallError> {
    if reply.request_id.as_slice() != expected_request_id.as_bytes().as_slice() {
        return Err(violation());
    }
    if reply.selected_version != PROTOCOL_V1 {
        return Err(violation());
    }
    let method = method_from_wire(reply.method)?;
    if method != expected_method {
        return Err(violation());
    }
    let required_capability = expected_method.required_capability();
    if expected_capability != required_capability || reply.capability != required_capability {
        return Err(violation());
    }
    let result = reply.result.as_ref().ok_or_else(violation)?;
    let result = result_from_wire(result, method)?;

    match expected_method {
        ApplicationMethod::PublishGeneration => {
            let expected = expected_attempt.ok_or_else(violation)?;
            let echo = match reply.echo.as_ref().ok_or_else(violation)? {
                wire::publication_reply::Echo::Attempt(wire_attempt) => wire_attempt,
                wire::publication_reply::Echo::CanonicalIntent(_) => return Err(violation()),
            };
            let echoed =
                attempt_from_wire(echo, Some(expected_request_id)).map_err(|_| violation())?;
            if &echoed != expected {
                return Err(violation());
            }
            Ok(ApplicationOutcome::Publish {
                request_id: expected_request_id,
                capability: reply.capability,
                attempt: echoed,
                result,
            })
        }
        ApplicationMethod::ReconcilePublication => {
            let expected = expected_intent.ok_or_else(violation)?;
            let bytes = match reply.echo.as_ref().ok_or_else(violation)? {
                wire::publication_reply::Echo::CanonicalIntent(bytes) => bytes,
                wire::publication_reply::Echo::Attempt(_) => return Err(violation()),
            };
            let canonical = expected.encode().map_err(|_| violation())?;
            if bytes.as_slice() != canonical.as_slice() {
                return Err(violation());
            }
            let decoded =
                PublicationIntent::decode(bytes, expected.shard()).map_err(|_| violation())?;
            if &decoded != expected {
                return Err(violation());
            }
            Ok(ApplicationOutcome::Reconcile {
                request_id: expected_request_id,
                capability: reply.capability,
                intent: decoded,
                result,
            })
        }
    }
}

/// Reject an unsupported `authority` request body before the server dispatches.
pub(crate) fn decode_reconcile_intent(
    bytes: &[u8],
    shard: LogicalShardId,
    request_id: RequestId,
) -> Result<PublicationIntent, ServiceError> {
    PublicationIntent::decode(bytes, shard).map_err(|_| wire_invalid(Some(request_id)))
}

/// Encodes a reply and enforces the fixed 16,384-byte ceiling in this direction.
pub(crate) fn encode_reply_checked(
    reply: &wire::PublicationReply,
) -> Result<Vec<u8>, ServiceError> {
    if reply.encoded_len() > crate::service::MAX_MESSAGE_BYTES {
        return Err(ServiceError::early(ErrorCode::Internal));
    }
    Ok(reply.encode_to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::{Incarnation, NodeId};
    use crate::publication::{
        AdmissionFailure, CallerError, CommittedGeneration, CommittedGenerationId, GrantId,
        InstalledOwner, MetadataError, OwnerEpoch, PointerRevision, PublicationId,
        PublicationIntent, PublishAttempt, PublishError, ReconcileOutcome, RecoveryGeneration,
    };
    use crate::service::application::{ApplicationOutcome, PublicationCallResult};
    use crate::service::{
        CAP_PUBLISH_GENERATION_V1, CAP_RECONCILE_PUBLICATION_V1, PROTOCOL_V1, RequestId,
    };
    use quervant_core::index::IndexError;
    use quervant_objectstore::ObjectStoreError;

    fn rid(byte: u8) -> RequestId {
        RequestId::new(&[byte; 16]).unwrap()
    }

    fn descriptor(byte: u8, length: u64) -> ContentDescriptor {
        ContentDescriptor::new(length, ContentDigest::from_sha256_v1_bytes([byte; 32]))
    }

    fn test_shard() -> LogicalShardId {
        RoutingTopology::new(2)
            .unwrap()
            .shard(
                ClusterId::from_bytes([0x21; 16]).unwrap(),
                IndexId::new(1).unwrap(),
                0,
            )
            .unwrap()
    }

    fn grant(epoch: u64) -> GrantId {
        GrantId::from_parts(
            RecoveryGeneration::new(1).unwrap(),
            OwnerEpoch::new(epoch).unwrap(),
        )
    }

    fn attempt(committed_base: bool) -> PublishAttempt {
        let base = if committed_base {
            RemoteBaseGeneration::Committed(RemoteGeneration::new(1, descriptor(0x11, 64)).unwrap())
        } else {
            RemoteBaseGeneration::Empty
        };
        let generation = if committed_base { 2 } else { 1 };
        PublishAttempt::new(
            test_shard(),
            RecoveryGeneration::new(1).unwrap(),
            grant(1),
            PointerRevision::new(3).unwrap(),
            base,
            RemoteGeneration::new(generation, descriptor(0x22, 128)).unwrap(),
            PublicationId::from_bytes([0xa1; 16]).unwrap(),
        )
        .unwrap()
    }

    fn intent(attempt: PublishAttempt) -> PublicationIntent {
        PublicationIntent::new(
            attempt,
            InstalledOwner::new(
                NodeId::new(1).unwrap(),
                Incarnation::new(1).unwrap(),
                OwnerEpoch::new(1).unwrap(),
                grant(1),
                RecoveryGeneration::new(1).unwrap(),
            )
            .unwrap(),
        )
        .unwrap()
    }

    fn publish_reply(
        attempt: &PublishAttempt,
        result: PublicationCallResult,
    ) -> wire::PublicationReply {
        let outcome = ApplicationOutcome::Publish {
            request_id: rid(0x31),
            capability: CAP_PUBLISH_GENERATION_V1,
            attempt: attempt.clone(),
            result,
        };
        reply_from_outcome(&outcome, PROTOCOL_V1).unwrap()
    }

    fn reconcile_reply(
        intent: &PublicationIntent,
        result: PublicationCallResult,
    ) -> wire::PublicationReply {
        let outcome = ApplicationOutcome::Reconcile {
            request_id: rid(0x32),
            capability: CAP_RECONCILE_PUBLICATION_V1,
            intent: intent.clone(),
            result,
        };
        reply_from_outcome(&outcome, PROTOCOL_V1).unwrap()
    }

    #[test]
    fn header_and_attempt_round_trip_and_descriptor_validation() {
        let header = HeaderInput {
            request_id: vec![1; 16],
            supported_versions: vec![1],
            required_capabilities: vec![3, 4],
            optional_capabilities: vec![9],
            timeout_ms: 1234,
        };
        assert_eq!(header_from_wire(header_to_wire(&header)), header);

        for committed in [false, true] {
            let original = attempt(committed);
            let wire_attempt = attempt_to_wire(&original);
            assert_eq!(
                attempt_from_wire(&wire_attempt, Some(rid(1))).unwrap(),
                original
            );
        }

        let mut bad = attempt_to_wire(&attempt(false));
        bad.candidate
            .as_mut()
            .unwrap()
            .manifest
            .as_mut()
            .unwrap()
            .algorithm = 2;
        assert_eq!(
            attempt_from_wire(&bad, Some(rid(1))).unwrap_err().code(),
            ErrorCode::InvalidRequest
        );
        let mut bad = attempt_to_wire(&attempt(false));
        bad.candidate
            .as_mut()
            .unwrap()
            .manifest
            .as_mut()
            .unwrap()
            .length = 0;
        assert!(attempt_from_wire(&bad, Some(rid(1))).is_err());
        let mut bad = attempt_to_wire(&attempt(false));
        bad.candidate
            .as_mut()
            .unwrap()
            .manifest
            .as_mut()
            .unwrap()
            .digest = vec![0; 31];
        assert!(attempt_from_wire(&bad, Some(rid(1))).is_err());
        let mut bad = attempt_to_wire(&attempt(false));
        bad.candidate.as_mut().unwrap().generation = 0;
        assert!(attempt_from_wire(&bad, Some(rid(1))).is_err());
        let mut bad = attempt_to_wire(&attempt(false));
        bad.recovery_generation = 0;
        assert!(attempt_from_wire(&bad, Some(rid(1))).is_err());
        let mut bad = attempt_to_wire(&attempt(false));
        bad.grant_id = vec![0; 16];
        assert!(attempt_from_wire(&bad, Some(rid(1))).is_err());
        let mut bad = attempt_to_wire(&attempt(false));
        bad.expected_revision = 0;
        assert!(attempt_from_wire(&bad, Some(rid(1))).is_err());
        let mut bad = attempt_to_wire(&attempt(false));
        bad.publication_id = vec![0; 16];
        assert!(attempt_from_wire(&bad, Some(rid(1))).is_err());
        let mut bad = attempt_to_wire(&attempt(false));
        bad.shard = None;
        assert!(attempt_from_wire(&bad, Some(rid(1))).is_err());
        let mut bad = attempt_to_wire(&attempt(false));
        bad.shard.as_mut().unwrap().cluster = vec![0; 15];
        assert!(attempt_from_wire(&bad, Some(rid(1))).is_err());
        let mut bad = attempt_to_wire(&attempt(false));
        bad.shard.as_mut().unwrap().cluster = vec![0; 16];
        assert!(attempt_from_wire(&bad, Some(rid(1))).is_err());
        let mut bad = attempt_to_wire(&attempt(false));
        bad.shard.as_mut().unwrap().index = 0;
        assert!(attempt_from_wire(&bad, Some(rid(1))).is_err());
        let mut bad = attempt_to_wire(&attempt(false));
        bad.shard.as_mut().unwrap().shard = u32::MAX;
        assert!(attempt_from_wire(&bad, Some(rid(1))).is_err());
        let mut bad = attempt_to_wire(&attempt(false));
        bad.base = None;
        assert!(attempt_from_wire(&bad, Some(rid(1))).is_err());
        let mut bad = attempt_to_wire(&attempt(false));
        bad.base = Some(wire::BaseGeneration { kind: None });
        assert!(attempt_from_wire(&bad, Some(rid(1))).is_err());
        let mut bad = attempt_to_wire(&attempt(false));
        bad.candidate = None;
        assert!(attempt_from_wire(&bad, Some(rid(1))).is_err());
        let mut bad = attempt_to_wire(&attempt(false));
        bad.grant_id = vec![0; 15];
        assert!(attempt_from_wire(&bad, Some(rid(1))).is_err());
    }

    #[test]
    fn all_reconcile_outcomes_and_cancelled_round_trip() {
        let a = attempt(false);
        let i = intent(a.clone());
        let winner = CommittedGeneration::new(
            CommittedGenerationId::new(2).unwrap(),
            descriptor(0x33, 64),
            PublicationId::from_bytes([0x44; 16]).unwrap(),
            descriptor(0x55, 96),
        )
        .unwrap();
        let outcomes = [
            ReconcileOutcome::CommittedCurrent,
            ReconcileOutcome::CommittedHistorical,
            ReconcileOutcome::Conflict { winner },
            ReconcileOutcome::Rejected,
            ReconcileOutcome::OutcomeUnknown,
        ];
        for outcome in outcomes {
            let reply = publish_reply(&a, PublicationCallResult::Completed(outcome));
            let decoded = outcome_from_reply(
                reply,
                ApplicationMethod::PublishGeneration,
                rid(0x31),
                CAP_PUBLISH_GENERATION_V1,
                Some(&a),
                None,
            )
            .unwrap();
            assert!(
                matches!(decoded.result(), PublicationCallResult::Completed(actual) if *actual == outcome),
                "publish outcome {outcome:?}"
            );

            let reply = reconcile_reply(&i, PublicationCallResult::Completed(outcome));
            let decoded = outcome_from_reply(
                reply,
                ApplicationMethod::ReconcilePublication,
                rid(0x32),
                CAP_RECONCILE_PUBLICATION_V1,
                None,
                Some(&i),
            )
            .unwrap();
            assert!(
                matches!(decoded.result(), PublicationCallResult::Completed(actual) if *actual == outcome),
                "reconcile outcome {outcome:?}"
            );
        }
        let cancelled = reconcile_reply(&i, PublicationCallResult::Cancelled);
        let decoded = outcome_from_reply(
            cancelled,
            ApplicationMethod::ReconcilePublication,
            rid(0x32),
            CAP_RECONCILE_PUBLICATION_V1,
            None,
            Some(&i),
        )
        .unwrap();
        assert!(matches!(decoded.result(), PublicationCallResult::Cancelled));
        assert_eq!(
            result_to_wire(
                &PublicationCallResult::Cancelled,
                ApplicationMethod::PublishGeneration
            )
            .unwrap_err()
            .code(),
            ErrorCode::Internal
        );
    }

    #[test]
    fn all_publish_error_categories_round_trip_without_provider_text() {
        let mut errors = Vec::new();
        for caller in [
            CallerError::InvalidEnrollment,
            CallerError::WrongRole,
            CallerError::NotEnrolled,
            CallerError::NotANode,
        ] {
            errors.push(PublishError::NotAuthorized(caller));
        }
        for admission in [
            AdmissionFailure::NotLeader,
            AdmissionFailure::NotProvisioned,
            AdmissionFailure::Assignment,
            AdmissionFailure::Grant,
            AdmissionFailure::Incarnation,
            AdmissionFailure::Gate,
            AdmissionFailure::Authority,
        ] {
            errors.push(PublishError::NotAdmitted(admission));
        }
        let metadata_errors = [
            MetadataError::InvalidInput,
            MetadataError::UnsupportedFormat,
            MetadataError::RecordTooLarge,
            MetadataError::CorruptRecord,
            MetadataError::WrongShard,
            MetadataError::IdentityConflict,
            MetadataError::MissingAuthority,
            MetadataError::MissingMetadata,
            MetadataError::InconsistentAuthority,
            MetadataError::UnsupportedStore,
            MetadataError::Rejected(ObjectStoreError::Backend {
                detail: "PROVIDER-SECRET-TEXT".to_owned(),
            }),
            MetadataError::Unavailable(ObjectStoreError::Backend {
                detail: "PROVIDER-SECRET-TEXT".to_owned(),
            }),
            MetadataError::Deadline,
            MetadataError::OutcomeUnknown(Some(ObjectStoreError::Timeout)),
        ];
        for metadata in &metadata_errors {
            let category = metadata_to_wire(metadata);
            assert_ne!(
                category as u32,
                wire::MetadataFailureCategory::MetadataFailureUnspecified as u32
            );
        }
        for metadata in metadata_errors {
            errors.push(PublishError::Metadata(metadata));
        }
        errors.extend([
            PublishError::Deadline,
            PublishError::Unavailable,
            PublishError::OutcomeUnknown,
        ]);
        for error in &errors {
            let failure = publish_error_to_wire(error);
            let encoded = failure.encode_to_vec();
            assert!(
                !String::from_utf8_lossy(&encoded).contains("PROVIDER-SECRET-TEXT"),
                "provider detail must not be serialized"
            );
            let decoded = publish_error_from_wire(&failure).unwrap();
            match (error, &decoded) {
                (PublishError::NotAuthorized(a), PublishError::NotAuthorized(b)) => {
                    assert_eq!(a, b)
                }
                (PublishError::NotAdmitted(a), PublishError::NotAdmitted(b)) => assert_eq!(a, b),
                (PublishError::Metadata(a), PublishError::Metadata(b)) => {
                    assert_eq!(metadata_to_wire(a), metadata_to_wire(b))
                }
                (PublishError::Deadline, PublishError::Deadline)
                | (PublishError::Unavailable, PublishError::Unavailable)
                | (PublishError::OutcomeUnknown, PublishError::OutcomeUnknown) => {}
                other => panic!("mismatched error round trip {other:?}"),
            }
        }

        let candidate = PublishError::Candidate(IndexError::InvalidConfiguration {
            detail: "CORE-SECRET-DETAIL".to_owned(),
        });
        let failure = publish_error_to_wire(&candidate);
        let encoded = failure.encode_to_vec();
        assert!(!String::from_utf8_lossy(&encoded).contains("CORE-SECRET-DETAIL"));
        match publish_error_from_wire(&failure).unwrap() {
            PublishError::Candidate(IndexError::InvalidConfiguration { detail }) => {
                assert!(!detail.contains("CORE-SECRET-DETAIL"));
            }
            other => panic!("expected candidate failure, got {other:?}"),
        }
    }

    #[test]
    fn invalid_reply_fields_and_closed_enums_fail_closed() {
        let a = attempt(false);
        let i = intent(a.clone());
        let base = publish_reply(
            &a,
            PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent),
        );
        let check = |reply: wire::PublicationReply| {
            assert!(
                outcome_from_reply(
                    reply,
                    ApplicationMethod::PublishGeneration,
                    rid(0x31),
                    CAP_PUBLISH_GENERATION_V1,
                    Some(&a),
                    None,
                )
                .is_err()
            );
        };
        let mut reply = base.clone();
        reply.request_id = vec![0x99; 16];
        check(reply);
        let mut reply = base.clone();
        reply.selected_version = 2;
        check(reply);
        let mut reply = base.clone();
        reply.method = 99;
        check(reply);
        let mut reply = base.clone();
        reply.method = wire::AuthorityMethod::Unspecified as i32;
        check(reply);
        let mut reply = base.clone();
        reply.method = wire::AuthorityMethod::ReconcilePublication as i32;
        check(reply);
        let mut reply = base.clone();
        reply.capability = 0;
        check(reply);
        let mut reply = base.clone();
        reply.echo = None;
        check(reply);
        let mut reply = base.clone();
        reply.echo = Some(wire::publication_reply::Echo::CanonicalIntent(vec![1]));
        check(reply);
        let mut reply = base.clone();
        if let Some(wire::publication_reply::Echo::Attempt(echo)) = reply.echo.as_mut() {
            echo.publication_id[0] ^= 0xff;
        }
        check(reply);
        let mut reply = base.clone();
        reply.result = None;
        check(reply);
        let mut reply = base.clone();
        if let Some(wire::PublicationResult {
            kind: Some(wire::publication_result::Kind::Completed(outcome)),
        }) = reply.result.as_mut()
        {
            outcome.outcome = None;
        }
        check(reply);
        let mut reply = base.clone();
        reply.result = Some(wire::PublicationResult {
            kind: Some(wire::publication_result::Kind::Failed(
                wire::PublishFailure {
                    failure: Some(wire::publish_failure::Failure::NotAuthorized(
                        wire::CallerFailure { category: 99 },
                    )),
                },
            )),
        });
        check(reply);
        let mut reply = base.clone();
        reply.result = Some(wire::PublicationResult {
            kind: Some(wire::publication_result::Kind::Failed(
                wire::PublishFailure {
                    failure: Some(wire::publish_failure::Failure::NotAuthorized(
                        wire::CallerFailure { category: 0 },
                    )),
                },
            )),
        });
        check(reply);
        let mut reply = base.clone();
        reply.result = Some(wire::PublicationResult {
            kind: Some(wire::publication_result::Kind::Failed(
                wire::PublishFailure {
                    failure: Some(wire::publish_failure::Failure::NotAdmitted(
                        wire::AdmissionFailure { category: 0 },
                    )),
                },
            )),
        });
        check(reply);
        let mut reply = base.clone();
        reply.result = Some(wire::PublicationResult {
            kind: Some(wire::publication_result::Kind::Failed(
                wire::PublishFailure {
                    failure: Some(wire::publish_failure::Failure::Metadata(
                        wire::MetadataFailure { category: 0 },
                    )),
                },
            )),
        });
        check(reply);

        // Reconcile echo mismatches and malformed conflict winners.
        let reconcile = reconcile_reply(
            &i,
            PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent),
        );
        let check_reconcile = |reply: wire::PublicationReply| {
            assert!(
                outcome_from_reply(
                    reply,
                    ApplicationMethod::ReconcilePublication,
                    rid(0x32),
                    CAP_RECONCILE_PUBLICATION_V1,
                    None,
                    Some(&i),
                )
                .is_err()
            );
        };
        let mut reply = reconcile.clone();
        if let Some(wire::publication_reply::Echo::CanonicalIntent(bytes)) = reply.echo.as_mut() {
            bytes[0] ^= 0xff;
        }
        check_reconcile(reply);
        let mut reply = reconcile.clone();
        reply.echo = Some(wire::publication_reply::Echo::Attempt(
            wire::PublishAttempt::default(),
        ));
        check_reconcile(reply);
        let mut reply = reconcile;
        reply.result = Some(wire::PublicationResult {
            kind: Some(wire::publication_result::Kind::Completed(
                wire::ReconcileOutcome {
                    outcome: Some(wire::reconcile_outcome::Outcome::Conflict(
                        wire::OutcomeConflict {
                            winner: Some(wire::CommittedGeneration {
                                generation: 0,
                                manifest: None,
                                publication_id: vec![0; 16],
                                intent: None,
                            }),
                        },
                    )),
                },
            )),
        });
        check_reconcile(reply);

        // Closed failure categories reject unknown/unspecified values.
        for category in [0, 99] {
            let wire_failure = wire::PublishFailure {
                failure: Some(wire::publish_failure::Failure::NotAdmitted(
                    wire::AdmissionFailure { category },
                )),
            };
            assert!(publish_error_from_wire(&wire_failure).is_err());
        }
        let missing = wire::PublishFailure { failure: None };
        assert!(publish_error_from_wire(&missing).is_err());
        let missing_outcome = wire::ReconcileOutcome { outcome: None };
        assert!(outcome_from_wire(&missing_outcome).is_err());
    }

    #[test]
    fn reply_size_ceiling_and_shard_helpers_are_checked() {
        let reply = publish_reply(
            &attempt(false),
            PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent),
        );
        assert!(encode_reply_checked(&reply).unwrap().len() <= crate::service::MAX_MESSAGE_BYTES);
        let too_large = wire::PublicationReply {
            echo: Some(wire::publication_reply::Echo::CanonicalIntent(vec![
                0u8;
                crate::service::MAX_MESSAGE_BYTES
                    + 1
            ])),
            ..wire::PublicationReply::default()
        };
        assert_eq!(
            encode_reply_checked(&too_large).unwrap_err().code(),
            ErrorCode::Internal
        );
        let shard_wire = shard_to_wire_public(test_shard());
        assert_eq!(
            shard_from_reconcile_wire(&shard_wire, None).unwrap(),
            test_shard()
        );
    }
}
