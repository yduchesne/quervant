//! Public-only D04-C contract tests.
//!
//! These use the exported `quervant_distributed::publication` surface, actual
//! `ObjectKey` values and real `ContentDescriptor`s. They perform no service
//! I/O and treat every transition as a structural proposal only.

use quervant_distributed::catalog::{ClusterId, IndexId, RoutingTopology};
use quervant_distributed::control::{
    ControlError, Coordinator, Incarnation, NodeId, OwnershipInstallation,
};
use quervant_distributed::publication::{
    CommittedGeneration, CommittedGenerationId, GrantId, InstalledOwner, OwnerEpoch,
    PointerRevision, PointerState, PublicationError, PublicationId, PublicationPointer,
    RecoveryGeneration, RecoveryOperationId, Transition, history_key, intent_key, manifest_key,
    pointer_key, segment_key, state_key,
};
use quervant_objectstore::{ContentDescriptor, ContentDigest, ObjectKey};

const INITIAL_GOLDEN: &str = "5150554200010000212121212121212121212121212121210000000000000001000000000000000000000001000000000000000101000000c90eb455a0cff2cebccc87283f1909d7d62449216d013ae2b8b75e4534d94bd6";
const ABC_DIGEST: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

fn shard() -> quervant_distributed::catalog::LogicalShardId {
    RoutingTopology::new(1024)
        .unwrap()
        .shard(
            ClusterId::from_bytes([0x21; 16]).unwrap(),
            IndexId::new(1).unwrap(),
            0,
        )
        .unwrap()
}

fn owner() -> InstalledOwner {
    InstalledOwner::new(
        NodeId::new(1).unwrap(),
        Incarnation::new(1).unwrap(),
        OwnerEpoch::new(1).unwrap(),
        GrantId::from_parts(
            RecoveryGeneration::new(1).unwrap(),
            OwnerEpoch::new(1).unwrap(),
        ),
        RecoveryGeneration::new(1).unwrap(),
    )
    .unwrap()
}

fn candidate(
    generation: u64,
    manifest: &[u8],
    publication: u8,
    intent: &[u8],
) -> CommittedGeneration {
    CommittedGeneration::new(
        CommittedGenerationId::new(generation).unwrap(),
        ContentDescriptor::of(manifest),
        PublicationId::from_bytes([publication; 16]).unwrap(),
        ContentDescriptor::of(intent),
    )
    .unwrap()
}

fn changed(result: Result<Transition, PublicationError>) -> PublicationPointer {
    match result.expect("expected a changed transition") {
        Transition::Changed(pointer) => pointer,
        Transition::Unchanged => panic!("expected a changed transition"),
    }
}

fn hex_bytes(text: &str) -> Vec<u8> {
    let raw = text.as_bytes();
    let mut bytes = Vec::with_capacity(raw.len() / 2);
    let (pairs, remainder) = raw.as_chunks::<2>();
    assert!(remainder.is_empty());
    for pair in pairs {
        let high = (pair[0] as char).to_digit(16).unwrap();
        let low = (pair[1] as char).to_digit(16).unwrap();
        bytes.push(((high << 4) | low) as u8);
    }
    bytes
}

#[test]
fn public_contract_initial_record_and_canonical_keys() {
    let shard = shard();
    let initial = PublicationPointer::initial(shard);
    let encoded = initial.encode().unwrap();
    assert_eq!(encoded, hex_bytes(INITIAL_GOLDEN));
    assert_eq!(
        PublicationPointer::decode(&encoded, shard).unwrap(),
        initial
    );
    assert_eq!(initial.revision().get(), 1);
    assert_eq!(initial.recovery_generation().get(), 1);
    assert_eq!(initial.state(), PointerState::Normal);

    let pointer: ObjectKey = pointer_key(shard).unwrap();
    assert_eq!(
        pointer.as_str(),
        "quervant/v1/clusters/21212121212121212121212121212121/indexes/0000000000000001/shards/00000000/authority/CURRENT"
    );
    let generation = CommittedGenerationId::new(1).unwrap();
    let publication = PublicationId::from_bytes([0xab; 16]).unwrap();
    let manifest = ContentDescriptor::of(b"abc");
    let digest = ContentDigest::sha256_v1(b"abc");
    assert!(
        intent_key(shard, generation, publication)
            .unwrap()
            .as_str()
            .ends_with(
                "/authority/intents/g-0000000000000001-abababababababababababababababab.intent"
            )
    );
    assert!(
        history_key(shard, generation)
            .unwrap()
            .as_str()
            .ends_with("/authority/history/g-0000000000000001.commit")
    );
    assert!(
        manifest_key(shard, generation, manifest)
            .unwrap()
            .as_str()
            .ends_with(&format!(
                "/data/index/manifests/g-0000000000000001-{ABC_DIGEST}.manifest"
            ))
    );
    assert!(
        segment_key(shard, digest)
            .unwrap()
            .as_str()
            .ends_with(&format!("/data/index/segments/{ABC_DIGEST}.seg"))
    );
    assert!(
        state_key(shard, digest)
            .unwrap()
            .as_str()
            .ends_with(&format!("/data/index/state/{ABC_DIGEST}.state"))
    );
}

#[test]
fn public_contract_owner_publication_and_recovery_sequence() {
    let shard = shard();
    let owner = owner();
    let mut pointer = PublicationPointer::initial(shard);
    pointer = changed(pointer.install_owner(
        PointerRevision::new(1).unwrap(),
        shard,
        RecoveryGeneration::new(1).unwrap(),
        owner,
    ));
    assert_eq!(pointer.revision().get(), 2);

    let first = candidate(1, b"manifest-1", 0xaa, b"intent-1");
    pointer = changed(pointer.publish_generation(
        pointer.revision(),
        shard,
        RecoveryGeneration::new(1).unwrap(),
        owner,
        None,
        first,
    ));
    assert_eq!(pointer.revision().get(), 3);
    assert_eq!(pointer.committed(), Some(first));

    let operation = RecoveryOperationId::from_source(pointer.recovery_generation()).unwrap();
    pointer = changed(pointer.begin_recovery(
        pointer.revision(),
        shard,
        pointer.recovery_generation(),
        operation,
    ));
    assert_eq!(pointer.state(), PointerState::Recovering);
    assert_eq!(pointer.owner(), None);
    assert_eq!(pointer.committed(), Some(first));

    assert_eq!(
        pointer
            .publish_generation(
                pointer.revision(),
                shard,
                RecoveryGeneration::new(2).unwrap(),
                owner,
                Some(first),
                candidate(2, b"manifest-2", 0xbb, b"intent-2"),
            )
            .unwrap_err(),
        PublicationError::InvalidState
    );

    pointer = changed(pointer.finish_recovery(pointer.revision(), shard, operation));
    assert_eq!(pointer.state(), PointerState::Normal);
    assert_eq!(pointer.recovery_operation(), Some(operation));
    assert_eq!(pointer.committed(), Some(first));

    let encoded = pointer.encode().unwrap();
    assert_eq!(
        PublicationPointer::decode(&encoded, shard).unwrap(),
        pointer
    );
}

#[test]
fn public_contract_replays_and_rejections_leave_the_input_usable() {
    let shard = shard();
    let pointer = changed(PublicationPointer::initial(shard).install_owner(
        PointerRevision::new(1).unwrap(),
        shard,
        RecoveryGeneration::new(1).unwrap(),
        owner(),
    ));
    assert_eq!(
        pointer
            .install_owner(
                PointerRevision::new(1).unwrap(),
                shard,
                RecoveryGeneration::new(1).unwrap(),
                owner(),
            )
            .unwrap(),
        Transition::Unchanged
    );

    let encoded = pointer.encode().unwrap();
    assert!(PublicationPointer::decode(&encoded, shard).is_ok());
    let mut corrupt = encoded.clone();
    let last = corrupt.len() - 1;
    corrupt[last] ^= 0xff;
    assert_eq!(
        PublicationPointer::decode(&corrupt, shard).unwrap_err(),
        PublicationError::ChecksumMismatch
    );
    assert!(PublicationPointer::decode(&encoded, shard).is_ok());
    assert_eq!(pointer.encode().unwrap(), encoded);

    let other_shard = RoutingTopology::new(1024)
        .unwrap()
        .shard(
            ClusterId::from_bytes([0x21; 16]).unwrap(),
            IndexId::new(1).unwrap(),
            1,
        )
        .unwrap();
    assert_eq!(
        PublicationPointer::decode(&encoded, other_shard).unwrap_err(),
        PublicationError::WrongShard
    );
    assert_eq!(
        pointer
            .install_owner(
                PointerRevision::new(2).unwrap(),
                shard,
                RecoveryGeneration::new(2).unwrap(),
                owner(),
            )
            .unwrap_err(),
        PublicationError::RecoveryMismatch
    );
}

#[test]
fn public_contract_repeated_publish_is_not_a_noop() {
    let shard = shard();
    let owner = owner();
    let pointer = changed(PublicationPointer::initial(shard).install_owner(
        PointerRevision::new(1).unwrap(),
        shard,
        RecoveryGeneration::new(1).unwrap(),
        owner,
    ));
    let first = candidate(1, b"manifest-1", 0xaa, b"intent-1");
    let pointer = changed(pointer.publish_generation(
        pointer.revision(),
        shard,
        RecoveryGeneration::new(1).unwrap(),
        owner,
        None,
        first,
    ));
    assert_eq!(
        pointer
            .publish_generation(
                pointer.revision(),
                shard,
                RecoveryGeneration::new(1).unwrap(),
                owner,
                Some(first),
                first,
            )
            .unwrap_err(),
        PublicationError::GenerationMismatch
    );
    assert_eq!(
        pointer
            .publish_generation(
                pointer.revision(),
                shard,
                RecoveryGeneration::new(1).unwrap(),
                owner,
                None,
                first,
            )
            .unwrap_err(),
        PublicationError::BaseMismatch
    );
}

/// The approved D04-E public signature: a trusted Coordinator operation over a
/// qualified conditional store that observes one installed ownership result.
#[allow(dead_code)]
fn installation_signature<'a, S: quervant_objectstore::ConditionalObjectStore>(
    coordinator: &'a mut Coordinator,
    shard: quervant_distributed::catalog::LogicalShardId,
    grant_id: GrantId,
    objects: &'a S,
) -> impl std::future::Future<Output = Result<OwnershipInstallation, ControlError>> + 'a {
    coordinator.install_owner(shard, grant_id, objects)
}

#[test]
fn public_contract_ownership_installation_result_is_exported() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<OwnershipInstallation>();
    // The result exposes only read-only observations of the installed owner and
    // the observed pointer revision; it carries no provider token or raw bytes.
    let owner: fn(&OwnershipInstallation) -> InstalledOwner = OwnershipInstallation::owner;
    let revision: fn(&OwnershipInstallation) -> PointerRevision = OwnershipInstallation::revision;
    let _ = (owner, revision);
}
