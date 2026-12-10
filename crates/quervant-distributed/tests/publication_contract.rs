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

// ---------------------------------------------------------------------------
// D04-G1 durable metadata public surface.
// ---------------------------------------------------------------------------

mod metadata_contract {
    use super::*;
    use quervant_core::remote::{RemoteBaseGeneration, RemoteGeneration};
    use quervant_distributed::publication::{
        AuthorityObservation, MetadataError, PublicationHistory, PublicationIntent, PublishAttempt,
        ReconcileOutcome, create_or_confirm_intent, preserve_current_history,
        read_authority_observation, reconcile_attempt,
    };
    use quervant_objectstore::{ContentDescriptor, FakeObjectStore, ObjectStoreCapabilities};
    use tokio::time::Instant;

    fn publication_id(byte: u8) -> PublicationId {
        PublicationId::from_bytes([byte; 16]).unwrap()
    }

    fn generation(value: u64) -> CommittedGenerationId {
        CommittedGenerationId::new(value).unwrap()
    }

    fn attempt(shard: quervant_distributed::catalog::LogicalShardId) -> PublishAttempt {
        PublishAttempt::new(
            shard,
            RecoveryGeneration::new(1).unwrap(),
            GrantId::from_parts(
                RecoveryGeneration::new(1).unwrap(),
                OwnerEpoch::new(1).unwrap(),
            ),
            PointerRevision::new(2).unwrap(),
            RemoteBaseGeneration::Empty,
            RemoteGeneration::new(1, ContentDescriptor::of(b"public manifest")).unwrap(),
            publication_id(0x91),
        )
        .unwrap()
    }

    fn intent(shard: quervant_distributed::catalog::LogicalShardId) -> PublicationIntent {
        PublicationIntent::new(attempt(shard), owner()).unwrap()
    }

    fn conditional() -> FakeObjectStore {
        FakeObjectStore::new(
            ObjectStoreCapabilities::IMMUTABLE_BASELINE.with_conditional_versioned_update(true),
        )
    }

    fn deadline() -> Instant {
        Instant::now() + std::time::Duration::from_secs(5)
    }

    fn seed_pointer(
        store: &FakeObjectStore,
        shard: quervant_distributed::catalog::LogicalShardId,
        pointer: PublicationPointer,
    ) {
        store.insert_raw(&pointer_key(shard).unwrap(), &pointer.encode().unwrap());
    }

    fn current_pointer(
        shard: quervant_distributed::catalog::LogicalShardId,
        committed: CommittedGeneration,
    ) -> PublicationPointer {
        let owner = owner();
        let pointer = changed(PublicationPointer::initial(shard).install_owner(
            PointerRevision::new(1).unwrap(),
            shard,
            RecoveryGeneration::new(1).unwrap(),
            owner,
        ));
        changed(pointer.publish_generation(
            pointer.revision(),
            shard,
            RecoveryGeneration::new(1).unwrap(),
            owner,
            None,
            committed,
        ))
    }

    #[test]
    fn public_metadata_records_round_trip_and_expose_canonical_identity() {
        let shard = shard();
        let intent = intent(shard);
        let encoded = intent.encode().unwrap();
        assert_eq!(encoded.len(), 206);
        assert_eq!(PublicationIntent::decode(&encoded, shard).unwrap(), intent);
        assert_eq!(intent.shard(), shard);
        assert_eq!(intent.generation(), 1);
        assert_eq!(intent.publication_id(), publication_id(0x91));
        assert_eq!(intent.expected_revision(), PointerRevision::new(2).unwrap());
        assert_eq!(intent.owner(), owner());
        assert_eq!(intent.base(), &RemoteBaseGeneration::Empty);
        let committed = intent.committed().unwrap();
        assert_eq!(committed.generation().get(), 1);
        assert_eq!(committed.manifest(), intent.candidate().manifest());
        assert_eq!(committed.publication_id(), intent.publication_id());
        assert_eq!(
            committed.intent(),
            ContentDescriptor::of(&encoded),
            "the committed intent descriptor is exactly the QINT bytes"
        );

        let history = PublicationHistory::new(shard, committed).unwrap();
        let encoded = history.encode().unwrap();
        assert_eq!(encoded.len(), 174);
        assert_eq!(history.generation(), committed.generation());
        assert_eq!(history.committed(), committed);
        assert_eq!(
            PublicationHistory::decode(&encoded, shard).unwrap(),
            history
        );
        assert!(
            intent_key(shard, committed.generation(), committed.publication_id())
                .unwrap()
                .as_str()
                .contains(
                    "/authority/intents/g-0000000000000001-91919191919191919191919191919191.intent"
                )
        );
        assert!(
            history_key(shard, committed.generation())
                .unwrap()
                .as_str()
                .contains("/authority/history/g-0000000000000001.commit")
        );
    }

    #[tokio::test]
    async fn public_metadata_helpers_create_observe_preserve_and_reconcile() {
        let shard = shard();
        let intent = intent(shard);
        let intent_bytes = intent.encode().unwrap();
        let committed = intent.committed().unwrap();
        let store = conditional();
        let created = create_or_confirm_intent(&store, &intent, deadline())
            .await
            .unwrap();
        assert_eq!(created, ContentDescriptor::of(&intent_bytes));
        assert_eq!(
            store.object(&intent_key(shard, generation(1), publication_id(0x91)).unwrap()),
            Some(intent_bytes.clone())
        );
        // A second exact creation confirms the same bytes without rewriting.
        let confirmed = create_or_confirm_intent(&store, &intent, deadline())
            .await
            .unwrap();
        assert_eq!(confirmed, created);

        seed_pointer(&store, shard, current_pointer(shard, committed));
        let observation: AuthorityObservation =
            read_authority_observation(&store, shard, deadline())
                .await
                .unwrap();
        assert_eq!(observation.shard(), shard);
        assert_eq!(observation.pointer().committed(), Some(committed));
        let _ = observation.version();
        let preserved = preserve_current_history(&store, &observation, deadline())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            preserved,
            ContentDescriptor::of(
                &PublicationHistory::new(shard, committed)
                    .unwrap()
                    .encode()
                    .unwrap()
            )
        );
        let history_object = store
            .object(&history_key(shard, generation(1)).unwrap())
            .expect("history record");
        assert_eq!(
            PublicationHistory::decode(&history_object, shard).unwrap(),
            PublicationHistory::new(shard, committed).unwrap()
        );
        assert_eq!(
            reconcile_attempt(&store, &intent, deadline())
                .await
                .unwrap(),
            ReconcileOutcome::CommittedCurrent
        );
        assert_eq!(store.put_calls(), 0);
        assert_eq!(store.delete_calls(), 0);

        // A conflicting same-scope record is never overwritten.
        let conflicting = PublicationIntent::new(
            attempt(shard),
            InstalledOwner::new(
                NodeId::new(2).unwrap(),
                Incarnation::new(2).unwrap(),
                OwnerEpoch::new(1).unwrap(),
                GrantId::from_parts(
                    RecoveryGeneration::new(1).unwrap(),
                    OwnerEpoch::new(1).unwrap(),
                ),
                RecoveryGeneration::new(1).unwrap(),
            )
            .unwrap(),
        )
        .unwrap();
        let key = intent_key(shard, generation(1), publication_id(0x91)).unwrap();
        assert!(matches!(
            create_or_confirm_intent(&store, &conflicting, deadline()).await,
            Err(MetadataError::IdentityConflict)
        ));
        assert_eq!(store.object(&key), Some(intent_bytes));
    }

    #[tokio::test]
    async fn public_metadata_reconciliation_is_read_only_for_later_generations() {
        let shard = shard();
        let first = intent(shard);
        let first_committed = first.committed().unwrap();
        let second = PublicationIntent::new(
            PublishAttempt::new(
                shard,
                RecoveryGeneration::new(1).unwrap(),
                GrantId::from_parts(
                    RecoveryGeneration::new(1).unwrap(),
                    OwnerEpoch::new(1).unwrap(),
                ),
                PointerRevision::new(3).unwrap(),
                RemoteBaseGeneration::Committed(
                    RemoteGeneration::new(1, ContentDescriptor::of(b"public manifest")).unwrap(),
                ),
                RemoteGeneration::new(2, ContentDescriptor::of(b"second manifest")).unwrap(),
                publication_id(0x92),
            )
            .unwrap(),
            owner(),
        )
        .unwrap();
        let second_committed = second.committed().unwrap();
        let store = conditional();
        store.insert_raw(
            &intent_key(shard, generation(1), publication_id(0x91)).unwrap(),
            &first.encode().unwrap(),
        );
        store.insert_raw(
            &intent_key(shard, generation(2), publication_id(0x92)).unwrap(),
            &second.encode().unwrap(),
        );
        store.insert_raw(
            &history_key(shard, generation(1)).unwrap(),
            &PublicationHistory::new(shard, first_committed)
                .unwrap()
                .encode()
                .unwrap(),
        );
        let pointer = changed(current_pointer(shard, first_committed).publish_generation(
            PointerRevision::new(3).unwrap(),
            shard,
            RecoveryGeneration::new(1).unwrap(),
            owner(),
            Some(first_committed),
            second_committed,
        ));
        seed_pointer(&store, shard, pointer);
        let before = store
            .object(&pointer_key(shard).unwrap())
            .expect("pointer bytes");
        assert_eq!(
            reconcile_attempt(&store, &first, deadline()).await.unwrap(),
            ReconcileOutcome::CommittedHistorical
        );
        assert_eq!(
            reconcile_attempt(&store, &second, deadline())
                .await
                .unwrap(),
            ReconcileOutcome::CommittedCurrent
        );
        assert_eq!(
            store.object(&pointer_key(shard).unwrap()),
            Some(before),
            "reconciliation never writes CURRENT"
        );
        assert_eq!(store.put_calls(), 0);
        assert_eq!(store.delete_calls(), 0);
    }
}
