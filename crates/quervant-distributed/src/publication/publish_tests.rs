//! D04-G2 unit tests for the sealed caller, the trust-supplied verifier policy
//! and the typed publication failure taxonomy.
//!
//! These tests are I/O-free: they assert construction, refusal and mapping
//! behavior only. Operational acceptance (admission, history ordering, the
//! single CAS, reconciliation) lives in
//! `control::tests::publication_g2` and the real-service cases.

use std::path::Path;

use quervant_core::index::IndexError;
use quervant_core::remote::RemoteTransferConfig;
use quervant_objectstore::ObjectStoreError;

use super::caller::{CallerError, MAX_ENROLLED_PRINCIPAL_BYTES, NodeEnrollment, PublicationCaller};
use super::metadata::MetadataError;
use super::publish::{
    AdmissionFailure, PublicationVerifier, PublishError, canonical_data_prefix, checked_successor,
    map_metadata, map_publication, map_submitted_metadata,
};
use super::types::{
    GrantId, InstalledOwner, OwnerEpoch, PublicationError, PublicationPointer, RecoveryGeneration,
};
use crate::catalog::{ClusterId, IndexId, LogicalShardId, RoutingTopology};
use crate::control::{Incarnation, NodeId};
use crate::publication::manifest_key;
use crate::publication::types::CommittedGenerationId;
use crate::service::{Principal, ServiceRole};

fn shard_with(ordinal: u32) -> LogicalShardId {
    RoutingTopology::new(4)
        .unwrap()
        .shard(
            ClusterId::from_bytes([0x21; 16]).unwrap(),
            IndexId::new(7).unwrap(),
            ordinal,
        )
        .unwrap()
}

fn shard() -> LogicalShardId {
    shard_with(0)
}

fn node(value: u64) -> NodeId {
    NodeId::new(value).unwrap()
}

fn incarnation(value: u64) -> Incarnation {
    Incarnation::new(value).unwrap()
}

fn enrollment(principal: &str, node_value: u64, incarn: u64) -> NodeEnrollment {
    NodeEnrollment::new(principal, node(node_value), incarnation(incarn)).unwrap()
}

fn principal(id: &str, role: ServiceRole) -> Principal {
    Principal::new(id.to_owned(), role)
}

#[test]
fn publication_g2_u1_caller_requires_search_node_role_and_enrollment() {
    let enrollment = enrollment("writer-1", 1, 1);
    assert_eq!(enrollment.principal_id(), "writer-1");
    assert_eq!(enrollment.node(), node(1));
    assert_eq!(enrollment.incarnation(), incarnation(1));
    assert!(
        !format!("{enrollment:?}").contains("writer-1"),
        "the enrolled principal id is redacted in diagnostics"
    );

    let caller =
        PublicationCaller::node(&principal("writer-1", ServiceRole::SearchNode), &enrollment)
            .expect("exact enrolled search node");
    assert_eq!(caller.node_identity(), Some((node(1), incarnation(1))));
    assert!(!caller.is_recovery());
    assert!(!format!("{caller:?}").contains("writer-1"));

    // Every other authenticated role is refused.
    for role in [
        ServiceRole::Coordinator,
        ServiceRole::QueryAggregator,
        ServiceRole::IndexingCoordinator,
        ServiceRole::PublicationAuthority,
    ] {
        assert_eq!(
            PublicationCaller::node(&principal("writer-1", role), &enrollment).unwrap_err(),
            CallerError::WrongRole,
            "{role:?} is not a publishing identity"
        );
    }

    // A different authenticated principal is not the enrolled node identity.
    assert_eq!(
        PublicationCaller::node(&principal("writer-2", ServiceRole::SearchNode), &enrollment)
            .unwrap_err(),
        CallerError::NotEnrolled
    );

    // Enrollment identifiers follow the D01 principal-id grammar.
    assert_eq!(
        NodeEnrollment::new("", node(1), incarnation(1)).unwrap_err(),
        CallerError::InvalidEnrollment
    );
    assert_eq!(
        NodeEnrollment::new("a b", node(1), incarnation(1)).unwrap_err(),
        CallerError::InvalidEnrollment
    );
    assert_eq!(
        NodeEnrollment::new("a/b", node(1), incarnation(1)).unwrap_err(),
        CallerError::InvalidEnrollment
    );
    assert_eq!(
        NodeEnrollment::new(
            "x".repeat(MAX_ENROLLED_PRINCIPAL_BYTES + 1),
            node(1),
            incarnation(1)
        )
        .unwrap_err(),
        CallerError::InvalidEnrollment
    );
    assert!(
        NodeEnrollment::new(
            "x".repeat(MAX_ENROLLED_PRINCIPAL_BYTES),
            node(1),
            incarnation(1)
        )
        .is_ok(),
        "the exact maximum length is admitted"
    );
    assert!(NodeEnrollment::new("a.b-c_9", node(1), incarnation(1)).is_ok());

    // Caller errors are typed and stable.
    assert_eq!(
        CallerError::InvalidEnrollment.to_string(),
        "invalid publication node enrollment"
    );
    assert_eq!(
        CallerError::WrongRole.to_string(),
        "publication caller role is not a search node"
    );
    assert_eq!(
        CallerError::NotEnrolled.to_string(),
        "publication caller is not enrolled for this node"
    );
    assert_eq!(
        CallerError::NotANode.to_string(),
        "publication caller is not a node identity"
    );
    assert!(std::error::Error::source(&CallerError::WrongRole).is_none());
}

#[test]
fn publication_g2_u2_recovery_form_is_not_a_node_identity() {
    let recovery = PublicationCaller::recovery();
    assert!(recovery.is_recovery());
    assert_eq!(recovery.node_identity(), None);
    assert_eq!(
        format!("{recovery:?}"),
        "PublicationCaller { form: \"recovery\" }"
    );
    assert_eq!(recovery, PublicationCaller::recovery());
    assert_ne!(
        recovery,
        PublicationCaller::node(
            &principal("writer-1", ServiceRole::SearchNode),
            &enrollment("writer-1", 1, 1)
        )
        .unwrap()
    );
}

#[test]
fn publication_g2_u3_canonical_data_prefix_matches_publication_keys() {
    let shard = shard();
    let prefix = canonical_data_prefix(shard).unwrap();
    assert_eq!(
        prefix.as_str(),
        format!(
            "quervant/v1/clusters/{}/indexes/0000000000000007/shards/00000000/data",
            "21212121212121212121212121212121"
        )
    );
    let descriptor = quervant_objectstore::ContentDescriptor::of(b"manifest bytes");
    let generation = CommittedGenerationId::new(3).unwrap();
    let publication_key = manifest_key(shard, generation, descriptor).unwrap();
    let core_key = prefix
        .object_key(&format!(
            "index/manifests/g-{:016x}-{}.manifest",
            generation.get(),
            descriptor.digest.to_hex()
        ))
        .unwrap();
    assert_eq!(core_key.as_str(), publication_key.as_str());
    assert!(prefix.contains(publication_key.as_str()));

    // Another shard can never address this shard's data namespace.
    let other = canonical_data_prefix(shard_with(1)).unwrap();
    assert_ne!(other.as_str(), prefix.as_str());
    assert!(!other.contains(publication_key.as_str()));
}

#[test]
fn publication_g2_u4_verifier_policy_is_trust_supplied() {
    let root = std::env::temp_dir().join("quervant-g2-unit-verifier");
    let verifier = PublicationVerifier::new(&root);
    assert_eq!(verifier.workspace_root(), Path::new(&root));
    let bounded = verifier
        .clone()
        .with_transfer(RemoteTransferConfig::default().with_max_total_http_requests(4))
        .with_limits(quervant_core::index::IndexLimits::default().with_max_manifest_bytes(4096));
    assert_eq!(bounded.workspace_root(), verifier.workspace_root());
    assert!(format!("{bounded:?}").contains("PublicationVerifier"));
}

#[test]
fn publication_g2_u5_failure_taxonomy_is_typed_and_closed() {
    let candidate = PublishError::Candidate(IndexError::InvalidConfiguration {
        detail: "bounded".to_owned(),
    });
    assert!(candidate.to_string().contains("candidate rejected"));
    assert!(std::error::Error::source(&candidate).is_some());
    assert!(std::error::Error::source(&PublishError::OutcomeUnknown).is_none());
    assert_eq!(
        PublishError::NotAdmitted(AdmissionFailure::Gate).to_string(),
        "publication not admitted: generation-1 normal recovery gate is closed or mismatched"
    );
    assert_eq!(
        PublishError::Deadline.to_string(),
        "publication deadline exceeded"
    );
    assert_eq!(
        PublishError::Unavailable.to_string(),
        "publication authority unavailable"
    );
    assert_eq!(
        PublishError::OutcomeUnknown.to_string(),
        "publication outcome unknown"
    );
    assert!(
        std::error::Error::source(&PublishError::NotAdmitted(AdmissionFailure::Grant)).is_none()
    );

    // Pre-submission metadata mapping preserves the exact distinction.
    assert!(matches!(
        map_metadata(MetadataError::Deadline),
        PublishError::Deadline
    ));
    assert!(matches!(
        map_metadata(MetadataError::Unavailable(ObjectStoreError::Timeout)),
        PublishError::Unavailable
    ));
    assert!(matches!(
        map_metadata(MetadataError::OutcomeUnknown(None)),
        PublishError::OutcomeUnknown
    ));
    assert!(matches!(
        map_metadata(MetadataError::CorruptRecord),
        PublishError::Metadata(MetadataError::CorruptRecord)
    ));

    // Post-submission mapping keeps structural evidence definitive and never
    // turns an unprovable submission into a rejection.
    assert!(matches!(
        map_submitted_metadata(MetadataError::CorruptRecord),
        PublishError::Metadata(MetadataError::CorruptRecord)
    ));
    assert!(matches!(
        map_submitted_metadata(MetadataError::IdentityConflict),
        PublishError::Metadata(MetadataError::IdentityConflict)
    ));
    assert!(matches!(
        map_submitted_metadata(MetadataError::MissingAuthority),
        PublishError::OutcomeUnknown
    ));
    assert!(matches!(
        map_submitted_metadata(MetadataError::MissingMetadata),
        PublishError::OutcomeUnknown
    ));
    assert!(matches!(
        map_submitted_metadata(MetadataError::Deadline),
        PublishError::OutcomeUnknown
    ));
    assert!(matches!(
        map_submitted_metadata(MetadataError::Unavailable(ObjectStoreError::Timeout)),
        PublishError::OutcomeUnknown
    ));
    assert!(matches!(
        map_submitted_metadata(MetadataError::OutcomeUnknown(Some(
            ObjectStoreError::Timeout
        ))),
        PublishError::OutcomeUnknown
    ));
    assert!(matches!(
        map_publication(PublicationError::BaseMismatch),
        PublishError::NotAdmitted(AdmissionFailure::Authority)
    ));
}

fn recovery(value: u64) -> RecoveryGeneration {
    RecoveryGeneration::new(value).unwrap()
}

#[test]
fn publication_g2_u6_publication_has_no_structural_noop_successor() {
    let shard = shard();
    let pointer = PublicationPointer::initial(shard);
    let owner = InstalledOwner::new(
        node(1),
        incarnation(1),
        OwnerEpoch::new(1).unwrap(),
        GrantId::from_parts(recovery(1), OwnerEpoch::new(1).unwrap()),
        recovery(1),
    )
    .unwrap();
    let installed = pointer
        .install_owner(pointer.revision(), shard, recovery(1), owner)
        .unwrap();
    let successor = checked_successor(installed).expect("one changed successor");
    assert_eq!(successor.owner(), Some(owner));

    // An exact structural replay is never a publication success.
    let replay = successor
        .install_owner(successor.revision(), shard, recovery(1), owner)
        .unwrap();
    assert!(matches!(
        checked_successor(replay),
        Err(PublishError::NotAdmitted(AdmissionFailure::Authority))
    ));
}
