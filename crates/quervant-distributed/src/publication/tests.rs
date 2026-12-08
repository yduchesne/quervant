//! Behavior-oriented D04-C tests for invariants I1–I5 and cases K/I/C/T/N.
//!
//! These tests exercise the public module surface plus crate-private structural
//! constructors. They never contact ObjectStore, etcd or the network, and they
//! never treat a pure transition as durable publication.

use std::collections::HashSet;
use std::ops::Range;

use sha2::{Digest, Sha256};

use quervant_objectstore::{ContentDescriptor, ContentDigest};

use crate::catalog::{ClusterId, IndexId, LogicalShardId, RoutingTopology};
use crate::control::{Incarnation, NodeId};

use super::codec::MAX_RECORD_BYTES;
use super::keys::{history_key, intent_key, manifest_key, pointer_key, segment_key, state_key};
use super::transition::Transition;
use super::types::{
    CommittedGeneration, CommittedGenerationId, GrantId, InstalledOwner, OwnerEpoch,
    PointerRevision, PointerState, PublicationError, PublicationId, PublicationPointer,
    PublicationResult, RecoveryGeneration, RecoveryOperationId,
};

const CLUSTER_HEX: &str = "21212121212121212121212121212121";
const INDEX_HEX: &str = "0000000000000001";
const ABC_DIGEST_HEX: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
const INITIAL_GOLDEN: &str = "5150554200010000212121212121212121212121212121210000000000000001000000000000000000000001000000000000000101000000c90eb455a0cff2cebccc87283f1909d7d62449216d013ae2b8b75e4534d94bd6";

const OFF_MAGIC: usize = 0;
const OFF_VERSION: usize = 4;
const OFF_RESERVED: usize = 6;
const OFF_CLUSTER: usize = 8;
const OFF_INDEX: usize = 24;
const OFF_SHARD: usize = 32;
const OFF_REVISION: usize = 36;
const OFF_RECOVERY: usize = 44;
const OFF_STATE: usize = 52;
const OFF_OPERATION_PRESENT: usize = 53;
const OFF_OWNER_PRESENT: usize = 54;
const OFF_COMMITTED_PRESENT: usize = 55;

// Offsets in a published pointer: initial -> owner installation -> publication.
// The recovery-operation block is absent, the owner is present and the committed
// block starts at byte 96.
const OFF_COMMITTED_GENERATION: usize = 96;
const OFF_MANIFEST_ALGORITHM: usize = 104;
const OFF_MANIFEST_LENGTH: usize = 105;
const OFF_PUBLICATION_ID: Range<usize> = 145..161;
const OFF_INTENT_ALGORITHM: usize = 161;
const OFF_INTENT_LENGTH: usize = 162;

fn cluster(byte: u8) -> ClusterId {
    ClusterId::from_bytes([byte; 16]).expect("nonzero cluster")
}

fn shard_with(cluster_byte: u8, index: u64, ordinal: u32) -> LogicalShardId {
    RoutingTopology::new(1024)
        .expect("valid topology")
        .shard(
            cluster(cluster_byte),
            IndexId::new(index).expect("nonzero index"),
            ordinal,
        )
        .expect("valid ordinal")
}

fn shard() -> LogicalShardId {
    shard_with(0x21, 1, 0)
}

fn revision(value: u64) -> PointerRevision {
    PointerRevision::new(value).expect("nonzero revision")
}

fn recovery(value: u64) -> RecoveryGeneration {
    RecoveryGeneration::new(value).expect("nonzero recovery generation")
}

fn epoch(value: u64) -> OwnerEpoch {
    OwnerEpoch::new(value).expect("nonzero epoch")
}

fn generation(value: u64) -> CommittedGenerationId {
    CommittedGenerationId::new(value).expect("nonzero generation")
}

fn publication(byte: u8) -> PublicationId {
    PublicationId::from_bytes([byte; 16]).expect("nonzero publication id")
}

fn grant(recovery_generation: u64, owner_epoch: u64) -> GrantId {
    GrantId::from_parts(recovery(recovery_generation), epoch(owner_epoch))
}

fn owner_with(
    node: u64,
    incarnation: u64,
    owner_epoch: u64,
    recovery_generation: u64,
) -> InstalledOwner {
    InstalledOwner::new(
        NodeId::new(node).expect("nonzero node"),
        Incarnation::new(incarnation).expect("nonzero incarnation"),
        epoch(owner_epoch),
        grant(recovery_generation, owner_epoch),
        recovery(recovery_generation),
    )
    .expect("matching grant")
}

fn owner() -> InstalledOwner {
    owner_with(1, 1, 1, 1)
}

fn descriptor(bytes: &[u8]) -> ContentDescriptor {
    ContentDescriptor::of(bytes)
}

fn candidate(
    generation_value: u64,
    manifest: &[u8],
    publication_byte: u8,
    intent: &[u8],
) -> CommittedGeneration {
    CommittedGeneration::new(
        generation(generation_value),
        descriptor(manifest),
        publication(publication_byte),
        descriptor(intent),
    )
    .expect("valid committed generation")
}

fn changed(result: PublicationResult<Transition>) -> PublicationPointer {
    match result.expect("expected a changed transition") {
        Transition::Changed(pointer) => pointer,
        Transition::Unchanged => panic!("expected a changed transition"),
    }
}

fn unchanged(result: PublicationResult<Transition>) {
    assert_eq!(
        result.expect("expected an unchanged transition"),
        Transition::Unchanged
    );
}

fn error<T: std::fmt::Debug>(result: PublicationResult<T>) -> PublicationError {
    result.expect_err("expected a typed failure")
}

fn hex_bytes(text: &str) -> Vec<u8> {
    assert_eq!(text.len() % 2, 0);
    let mut bytes = Vec::with_capacity(text.len() / 2);
    let raw = text.as_bytes();
    let (pairs, remainder) = raw.as_chunks::<2>();
    assert!(remainder.is_empty());
    for pair in pairs {
        let high = (pair[0] as char).to_digit(16).expect("hex high nibble");
        let low = (pair[1] as char).to_digit(16).expect("hex low nibble");
        bytes.push(((high << 4) | low) as u8);
    }
    bytes
}

fn test_checksum(body: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"quervant-publication-pointer-v1\0");
    hasher.update(body);
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Recompute the checksum so a structural mutation isolates the intended
/// semantic check from a checksum mismatch.
fn reseal(bytes: &mut [u8]) {
    let body_len = bytes.len() - 32;
    let integrity = {
        let mut hasher = Sha256::new();
        hasher.update(b"quervant-publication-pointer-v1\0");
        hasher.update(&bytes[..body_len]);
        let digest = hasher.finalize();
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest);
        out
    };
    bytes[body_len..].copy_from_slice(&integrity);
}

fn set_byte(bytes: &mut [u8], offset: usize, value: u8) {
    bytes[offset] = value;
    reseal(bytes);
}

fn set_u64(bytes: &mut [u8], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_be_bytes());
    reseal(bytes);
}

fn zero(bytes: &mut [u8], range: Range<usize>) {
    bytes[range].fill(0);
    reseal(bytes);
}

fn roundtrip(pointer: PublicationPointer) {
    let encoded = pointer.encode().expect("encode");
    let decoded = PublicationPointer::decode(&encoded, pointer.shard()).expect("decode");
    assert_eq!(decoded, pointer);
    assert_eq!(decoded.encode().expect("re-encode"), encoded);
}

fn installed_pointer() -> PublicationPointer {
    let pointer = PublicationPointer::initial(shard());
    changed(pointer.install_owner(pointer.revision(), shard(), recovery(1), owner()))
}

fn published_pointer() -> PublicationPointer {
    let pointer = installed_pointer();
    changed(pointer.publish_generation(
        pointer.revision(),
        shard(),
        recovery(1),
        owner(),
        None,
        candidate(1, b"manifest-1", 0xaa, b"intent-1"),
    ))
}

fn recovering_pointer() -> PublicationPointer {
    let pointer = published_pointer();
    let operation = RecoveryOperationId::from_source(pointer.recovery_generation()).expect("op");
    changed(pointer.begin_recovery(
        pointer.revision(),
        shard(),
        pointer.recovery_generation(),
        operation,
    ))
}

fn finished_pointer() -> PublicationPointer {
    let pointer = recovering_pointer();
    let operation = pointer.recovery_operation().expect("bound operation");
    changed(pointer.finish_recovery(pointer.revision(), shard(), operation))
}

fn owner_after_recovery_pointer() -> PublicationPointer {
    let pointer = finished_pointer();
    let new_recovery = pointer.recovery_generation();
    let new_owner = owner_with(1, 1, 1, new_recovery.get());
    changed(pointer.install_owner(pointer.revision(), shard(), new_recovery, new_owner))
}

fn owner_after_recovery_without_commit_pointer() -> PublicationPointer {
    let pointer = installed_pointer();
    let operation = RecoveryOperationId::from_source(pointer.recovery_generation()).unwrap();
    let pointer = changed(pointer.begin_recovery(
        pointer.revision(),
        shard(),
        pointer.recovery_generation(),
        operation,
    ));
    let pointer = changed(pointer.finish_recovery(pointer.revision(), shard(), operation));
    let new_recovery = pointer.recovery_generation();
    let new_owner = owner_with(1, 1, 1, new_recovery.get());
    changed(pointer.install_owner(pointer.revision(), shard(), new_recovery, new_owner))
}

fn max_option_pointer() -> PublicationPointer {
    let pointer = owner_after_recovery_pointer();
    let new_owner = pointer.owner().expect("owner");
    let base = pointer.committed();
    let next = match base {
        Some(base) => base.generation().checked_next().expect("next generation"),
        None => generation(1),
    };
    changed(pointer.publish_generation(
        pointer.revision(),
        shard(),
        pointer.recovery_generation(),
        new_owner,
        base,
        candidate(next.get(), b"manifest-2", 0xbb, b"intent-2"),
    ))
}

#[test]
fn k1_canonical_keys_are_exact_for_every_suffix() {
    let prefix = format!("quervant/v1/clusters/{CLUSTER_HEX}/indexes/{INDEX_HEX}/shards/");
    let digest = ContentDigest::sha256_v1(b"abc");
    let manifest = descriptor(b"abc");
    let pub_id = publication(0xab);

    let shard_zero = shard();
    assert_eq!(
        pointer_key(shard_zero).expect("key").as_str(),
        format!("{prefix}00000000/authority/CURRENT")
    );
    assert_eq!(
        intent_key(shard_zero, generation(1), pub_id)
            .expect("key")
            .as_str(),
        format!(
            "{prefix}00000000/authority/intents/g-0000000000000001-{}.intent",
            pub_id
        )
    );
    assert_eq!(
        history_key(shard_zero, generation(1))
            .expect("key")
            .as_str(),
        format!("{prefix}00000000/authority/history/g-0000000000000001.commit")
    );
    assert_eq!(
        manifest_key(shard_zero, generation(1), manifest)
            .expect("key")
            .as_str(),
        format!(
            "{prefix}00000000/data/index/manifests/g-0000000000000001-{ABC_DIGEST_HEX}.manifest"
        )
    );
    assert_eq!(
        segment_key(shard_zero, digest).expect("key").as_str(),
        format!("{prefix}00000000/data/index/segments/{ABC_DIGEST_HEX}.seg")
    );
    assert_eq!(
        state_key(shard_zero, digest).expect("key").as_str(),
        format!("{prefix}00000000/data/index/state/{ABC_DIGEST_HEX}.state")
    );

    let shard_last = shard_with(0x21, 1, 1023);
    assert_eq!(
        pointer_key(shard_last).expect("key").as_str(),
        format!("{prefix}000003ff/authority/CURRENT")
    );
    assert_eq!(
        history_key(shard_last, generation(0x0102))
            .expect("key")
            .as_str(),
        format!("{prefix}000003ff/authority/history/g-0000000000000102.commit")
    );
}

#[test]
fn k2_manifest_keys_are_digest_specific_but_content_stable() {
    let first = descriptor(b"abc");
    let second = descriptor(b"abd");
    let same = descriptor(b"abc");

    let first_key = manifest_key(shard(), generation(7), first).expect("key");
    let second_key = manifest_key(shard(), generation(7), second).expect("key");
    let same_key = manifest_key(shard(), generation(7), same).expect("key");

    assert_ne!(first_key, second_key);
    assert_eq!(first_key, same_key);
    assert!(first_key.as_str().contains(ABC_DIGEST_HEX));
    assert!(second_key.as_str().ends_with(".manifest"));
}

#[test]
fn k3_shard_index_and_cluster_identities_never_collide() {
    let base = shard_with(0x21, 1, 0);
    let other_shard = shard_with(0x21, 1, 1);
    let other_index = shard_with(0x21, 2, 0);
    let other_cluster = shard_with(0x22, 1, 0);
    let digest = ContentDigest::sha256_v1(b"abc");

    let keys = [
        pointer_key(base).expect("key").as_str().to_string(),
        pointer_key(other_shard).expect("key").as_str().to_string(),
        pointer_key(other_index).expect("key").as_str().to_string(),
        pointer_key(other_cluster)
            .expect("key")
            .as_str()
            .to_string(),
        segment_key(base, digest).expect("key").as_str().to_string(),
        segment_key(other_shard, digest)
            .expect("key")
            .as_str()
            .to_string(),
        segment_key(other_index, digest)
            .expect("key")
            .as_str()
            .to_string(),
        segment_key(other_cluster, digest)
            .expect("key")
            .as_str()
            .to_string(),
    ];
    let unique: HashSet<&str> = keys.iter().map(String::as_str).collect();
    assert_eq!(unique.len(), keys.len());

    // No node, epoch, grant or name participates in key construction.
    let first = pointer_key(base).expect("key");
    let second = pointer_key(base).expect("key");
    assert_eq!(first, second);
    assert!(!first.as_str().contains("node"));
    assert!(!first.as_str().contains("epoch"));
    assert!(!first.as_str().contains("grant"));
}

#[test]
fn k_keys_reject_invalid_manifest_descriptors() {
    let empty = ContentDescriptor::new(0, ContentDigest::sha256_v1(b"abc"));
    assert_eq!(
        error(manifest_key(shard(), generation(1), empty)),
        PublicationError::InvalidInput
    );
}

#[test]
fn i1_numeric_identities_reject_zero_and_exhaust_at_max() {
    assert_eq!(
        error(PointerRevision::new(0)),
        PublicationError::InvalidInput
    );
    assert_eq!(
        error(RecoveryGeneration::new(0)),
        PublicationError::InvalidInput
    );
    assert_eq!(error(OwnerEpoch::new(0)), PublicationError::InvalidInput);
    assert_eq!(
        error(CommittedGenerationId::new(0)),
        PublicationError::InvalidInput
    );

    assert_eq!(PointerRevision::new(u64::MAX).unwrap().get(), u64::MAX);
    assert_eq!(RecoveryGeneration::new(u64::MAX).unwrap().get(), u64::MAX);
    assert_eq!(OwnerEpoch::new(u64::MAX).unwrap().get(), u64::MAX);
    assert_eq!(
        CommittedGenerationId::new(u64::MAX).unwrap().get(),
        u64::MAX
    );

    assert_eq!(
        error(PointerRevision::new(u64::MAX).unwrap().checked_next()),
        PublicationError::LimitExceeded
    );
    assert_eq!(
        error(RecoveryGeneration::new(u64::MAX).unwrap().checked_next()),
        PublicationError::LimitExceeded
    );
    assert_eq!(
        error(OwnerEpoch::new(u64::MAX).unwrap().checked_next()),
        PublicationError::LimitExceeded
    );
    assert_eq!(
        error(CommittedGenerationId::new(u64::MAX).unwrap().checked_next()),
        PublicationError::LimitExceeded
    );
    assert_eq!(
        PointerRevision::new(1)
            .unwrap()
            .checked_next()
            .unwrap()
            .get(),
        2
    );
    assert_eq!(PointerRevision::new(1).unwrap().to_string(), "1");
}

#[test]
fn i1_pair_identities_encode_big_endian_components() {
    let grant = GrantId::from_parts(
        RecoveryGeneration::new(0x0102_0304_0506_0708).unwrap(),
        OwnerEpoch::new(0x1112_1314_1516_1718).unwrap(),
    );
    assert_eq!(
        grant.as_bytes(),
        &[
            1, 2, 3, 4, 5, 6, 7, 8, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18
        ]
    );
    assert_eq!(
        grant.recovery_generation(),
        RecoveryGeneration::new(0x0102_0304_0506_0708).unwrap()
    );
    assert_eq!(
        grant.owner_epoch(),
        OwnerEpoch::new(0x1112_1314_1516_1718).unwrap()
    );
    assert_eq!(GrantId::from_bytes(*grant.as_bytes()).unwrap(), grant);

    let operation =
        RecoveryOperationId::from_source(RecoveryGeneration::new(5).unwrap()).expect("operation");
    let mut expected = [0u8; 16];
    expected[..8].copy_from_slice(&5u64.to_be_bytes());
    expected[8..].copy_from_slice(&6u64.to_be_bytes());
    assert_eq!(operation.as_bytes(), &expected);
    assert_eq!(operation.source().get(), 5);
    assert_eq!(operation.target().get(), 6);
    assert_eq!(
        RecoveryOperationId::from_bytes(expected).unwrap(),
        operation
    );
}

#[test]
fn i1_publication_id_has_distinct_lowercase_text_identity() {
    let id = publication(0xab);
    assert_eq!(id.to_string(), "abababababababababababababababab");
    assert_eq!(id.to_string().len(), 32);
    assert!(
        id.to_string()
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
    );
    assert_eq!(PublicationId::parse(&id.to_string()).unwrap(), id);
    assert_eq!(id.as_bytes(), &[0xab; 16]);
    assert_eq!(format!("{id:?}"), format!("PublicationId({id})"));
}

#[test]
fn i1_identity_display_and_pointer_debug_are_stable() {
    let grant = grant(1, 1);
    assert_eq!(grant.to_string(), "00000000000000010000000000000001");
    assert_eq!(format!("{grant:?}"), format!("GrantId({grant})"));

    let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
    assert_eq!(operation.to_string(), "00000000000000010000000000000002");
    assert_eq!(
        format!("{operation:?}"),
        format!("RecoveryOperationId({operation})")
    );

    let pointer = published_pointer();
    let debug = format!("{pointer:?}");
    assert!(debug.contains("PublicationPointer"));
    assert!(debug.contains("Normal"));
    assert!(debug.contains("CommittedGeneration"));
}

#[test]
fn i2_pair_and_identity_constructors_reject_zero_and_non_successors() {
    let zero = [0u8; 16];
    assert_eq!(
        error(GrantId::from_bytes(zero)),
        PublicationError::InvalidInput
    );
    let mut zero_recovery = zero;
    zero_recovery[8..].copy_from_slice(&1u64.to_be_bytes());
    assert_eq!(
        error(GrantId::from_bytes(zero_recovery)),
        PublicationError::InvalidInput
    );
    let mut zero_epoch = zero;
    zero_epoch[..8].copy_from_slice(&1u64.to_be_bytes());
    assert_eq!(
        error(GrantId::from_bytes(zero_epoch)),
        PublicationError::InvalidInput
    );

    assert_eq!(
        error(RecoveryOperationId::from_bytes(zero)),
        PublicationError::InvalidInput
    );
    let mut skipped = zero;
    skipped[..8].copy_from_slice(&5u64.to_be_bytes());
    skipped[8..].copy_from_slice(&7u64.to_be_bytes());
    assert_eq!(
        error(RecoveryOperationId::from_bytes(skipped)),
        PublicationError::InvalidInput
    );
    let mut reversed = zero;
    reversed[..8].copy_from_slice(&7u64.to_be_bytes());
    reversed[8..].copy_from_slice(&5u64.to_be_bytes());
    assert_eq!(
        error(RecoveryOperationId::from_bytes(reversed)),
        PublicationError::InvalidInput
    );
    let mut overflow = zero;
    overflow[..8].copy_from_slice(&u64::MAX.to_be_bytes());
    overflow[8..].copy_from_slice(&1u64.to_be_bytes());
    assert_eq!(
        error(RecoveryOperationId::from_bytes(overflow)),
        PublicationError::InvalidInput
    );
    assert_eq!(
        error(RecoveryOperationId::from_source(
            RecoveryGeneration::new(u64::MAX).unwrap()
        )),
        PublicationError::LimitExceeded
    );

    assert_eq!(
        error(PublicationId::from_bytes(zero)),
        PublicationError::InvalidInput
    );
    assert_eq!(
        error(PublicationId::parse("ABABABABABABABABABABABABABABABAB")),
        PublicationError::InvalidInput
    );
    assert_eq!(
        error(PublicationId::parse("abab")),
        PublicationError::InvalidInput
    );
    assert_eq!(
        error(PublicationId::parse("zbababababababababababababababab")),
        PublicationError::InvalidInput
    );
}

#[test]
fn i2_owner_and_committed_descriptor_relationships_are_validated() {
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    let wrong_recovery = GrantId::from_parts(recovery(2), epoch(1));
    assert_eq!(
        error(InstalledOwner::new(
            node,
            incarnation,
            epoch(1),
            wrong_recovery,
            recovery(1)
        )),
        PublicationError::InvalidInput
    );
    let wrong_epoch = GrantId::from_parts(recovery(1), epoch(2));
    assert_eq!(
        error(InstalledOwner::new(
            node,
            incarnation,
            epoch(1),
            wrong_epoch,
            recovery(1)
        )),
        PublicationError::InvalidInput
    );

    assert_eq!(
        error(CommittedGeneration::new(
            generation(1),
            ContentDescriptor::new(0, ContentDigest::sha256_v1(b"x")),
            publication(1),
            descriptor(b"intent")
        )),
        PublicationError::InvalidInput
    );
    assert_eq!(
        error(CommittedGeneration::new(
            generation(1),
            descriptor(b"manifest"),
            publication(1),
            ContentDescriptor::new(0, ContentDigest::sha256_v1(b"x"))
        )),
        PublicationError::InvalidInput
    );

    let committed = candidate(1, b"manifest", 1, b"intent");
    assert_eq!(committed.generation().get(), 1);
    assert_eq!(committed.manifest().length, 8);
    assert_eq!(committed.publication_id(), publication(1));
    assert_eq!(committed.intent().length, 6);
}

#[test]
fn i3_high_epoch_from_old_recovery_generation_is_stale() {
    let pointer = PublicationPointer::initial(shard());
    let first = owner_with(1, 1, 5, 1);
    let pointer = changed(pointer.install_owner(pointer.revision(), shard(), recovery(1), first));
    let operation = RecoveryOperationId::from_source(pointer.recovery_generation()).unwrap();
    let pointer = changed(pointer.begin_recovery(
        pointer.revision(),
        shard(),
        pointer.recovery_generation(),
        operation,
    ));
    let pointer = changed(pointer.finish_recovery(pointer.revision(), shard(), operation));

    let stale_high = owner_with(2, 2, 6, 1);
    assert_eq!(
        error(pointer.install_owner(pointer.revision(), shard(), recovery(1), stale_high)),
        PublicationError::RecoveryMismatch
    );

    let fresh = owner_with(2, 2, 1, 2);
    let pointer = changed(pointer.install_owner(pointer.revision(), shard(), recovery(2), fresh));
    assert_eq!(pointer.owner(), Some(fresh));
}

#[test]
fn c1_initial_golden_vector_and_exact_offsets() {
    let initial = PublicationPointer::initial(shard());
    let encoded = initial.encode().expect("encode");
    assert_eq!(encoded.len(), 88);
    assert_eq!(encoded, hex_bytes(INITIAL_GOLDEN));

    assert_eq!(&encoded[OFF_MAGIC..OFF_MAGIC + 4], b"QPUB");
    assert_eq!(&encoded[OFF_VERSION..OFF_VERSION + 2], &1u16.to_be_bytes());
    assert_eq!(&encoded[OFF_RESERVED..OFF_RESERVED + 2], &[0, 0]);
    assert_eq!(&encoded[OFF_CLUSTER..OFF_CLUSTER + 16], &[0x21; 16]);
    assert_eq!(&encoded[OFF_INDEX..OFF_INDEX + 8], &1u64.to_be_bytes());
    assert_eq!(&encoded[OFF_SHARD..OFF_SHARD + 4], &0u32.to_be_bytes());
    assert_eq!(
        &encoded[OFF_REVISION..OFF_REVISION + 8],
        &1u64.to_be_bytes()
    );
    assert_eq!(
        &encoded[OFF_RECOVERY..OFF_RECOVERY + 8],
        &1u64.to_be_bytes()
    );
    assert_eq!(encoded[OFF_STATE], 1);
    assert_eq!(encoded[OFF_OPERATION_PRESENT], 0);
    assert_eq!(encoded[OFF_OWNER_PRESENT], 0);
    assert_eq!(encoded[OFF_COMMITTED_PRESENT], 0);
    assert_eq!(&encoded[88 - 32..], &test_checksum(&encoded[..88 - 32])[..]);

    let decoded = PublicationPointer::decode(&encoded, shard()).expect("decode");
    assert_eq!(decoded, initial);
    assert_eq!(decoded.revision().get(), 1);
    assert_eq!(decoded.recovery_generation().get(), 1);
    assert_eq!(decoded.state(), PointerState::Normal);
    assert_eq!(decoded.recovery_operation(), None);
    assert_eq!(decoded.owner(), None);
    assert_eq!(decoded.committed(), None);
}

#[test]
fn c2_all_reachable_states_roundtrip() {
    roundtrip(PublicationPointer::initial(shard()));
    roundtrip(installed_pointer());
    roundtrip(published_pointer());
    roundtrip(recovering_pointer());
    roundtrip(finished_pointer());
    roundtrip(owner_after_recovery_pointer());
    roundtrip(owner_after_recovery_without_commit_pointer());
    roundtrip(max_option_pointer());
}

#[test]
fn c3_every_prefix_truncation_and_append_is_rejected() {
    for pointer in [PublicationPointer::initial(shard()), max_option_pointer()] {
        let encoded = pointer.encode().expect("encode");
        for length in 0..encoded.len() {
            assert!(
                PublicationPointer::decode(&encoded[..length], shard()).is_err(),
                "prefix length {length} must be rejected"
            );
        }
        let mut appended = encoded;
        appended.push(0);
        assert_eq!(
            error(PublicationPointer::decode(&appended, shard())),
            PublicationError::CorruptRecord
        );
    }
}

#[test]
fn c4_input_length_cap_is_enforced_before_parsing() {
    assert_eq!(
        error(PublicationPointer::decode(&[0u8; 513], shard())),
        PublicationError::RecordTooLarge
    );
    assert_eq!(
        error(PublicationPointer::decode(&[0u8; 512], shard())),
        PublicationError::CorruptRecord
    );
    let max = max_option_pointer();
    let encoded = max.encode().expect("encode");
    assert_eq!(encoded.len(), 250);
    assert!(encoded.len() <= MAX_RECORD_BYTES);
}

#[test]
fn c5_magic_version_reserved_tags_and_shard_are_checked() {
    let initial = PublicationPointer::initial(shard());
    let encoded = initial.encode().expect("encode");

    let mut wrong_magic = encoded.clone();
    set_byte(&mut wrong_magic, OFF_MAGIC, b'X');
    assert_eq!(
        error(PublicationPointer::decode(&wrong_magic, shard())),
        PublicationError::CorruptRecord
    );

    let mut wrong_version = encoded.clone();
    wrong_version[OFF_VERSION..OFF_VERSION + 2].copy_from_slice(&2u16.to_be_bytes());
    reseal(&mut wrong_version);
    assert_eq!(
        error(PublicationPointer::decode(&wrong_version, shard())),
        PublicationError::UnsupportedFormat
    );

    let mut reserved = encoded.clone();
    set_byte(&mut reserved, OFF_RESERVED, 1);
    assert_eq!(
        error(PublicationPointer::decode(&reserved, shard())),
        PublicationError::CorruptRecord
    );

    let mut state = encoded.clone();
    set_byte(&mut state, OFF_STATE, 3);
    assert_eq!(
        error(PublicationPointer::decode(&state, shard())),
        PublicationError::CorruptRecord
    );

    let mut operation_presence = encoded.clone();
    set_byte(&mut operation_presence, OFF_OPERATION_PRESENT, 2);
    assert_eq!(
        error(PublicationPointer::decode(&operation_presence, shard())),
        PublicationError::CorruptRecord
    );

    let mut owner_presence = encoded.clone();
    set_byte(&mut owner_presence, OFF_OWNER_PRESENT, 2);
    assert_eq!(
        error(PublicationPointer::decode(&owner_presence, shard())),
        PublicationError::CorruptRecord
    );

    let mut committed_presence = encoded.clone();
    set_byte(&mut committed_presence, OFF_COMMITTED_PRESENT, 2);
    assert_eq!(
        error(PublicationPointer::decode(&committed_presence, shard())),
        PublicationError::CorruptRecord
    );

    let published = published_pointer();
    let published_bytes = published.encode().expect("encode");
    let mut manifest_algorithm = published_bytes.clone();
    set_byte(&mut manifest_algorithm, OFF_MANIFEST_ALGORITHM, 2);
    assert_eq!(
        error(PublicationPointer::decode(&manifest_algorithm, shard())),
        PublicationError::UnsupportedFormat
    );
    let mut intent_algorithm = published_bytes;
    set_byte(&mut intent_algorithm, OFF_INTENT_ALGORITHM, 2);
    assert_eq!(
        error(PublicationPointer::decode(&intent_algorithm, shard())),
        PublicationError::UnsupportedFormat
    );

    assert_eq!(
        error(PublicationPointer::decode(&encoded, shard_with(0x21, 1, 1))),
        PublicationError::WrongShard
    );
    assert_eq!(
        error(PublicationPointer::decode(&encoded, shard_with(0x22, 1, 0))),
        PublicationError::WrongShard
    );
    assert_eq!(
        error(PublicationPointer::decode(&encoded, shard_with(0x21, 2, 0))),
        PublicationError::WrongShard
    );
}

#[test]
fn c6_checksum_corruption_is_distinct_from_checksum_correct_invalid_fields() {
    let initial = PublicationPointer::initial(shard());
    let mut encoded = initial.encode().expect("encode");
    let last = encoded.len() - 1;
    encoded[last] ^= 0xff;
    assert_eq!(
        error(PublicationPointer::decode(&encoded, shard())),
        PublicationError::ChecksumMismatch
    );

    let mut zero_cluster = initial.encode().expect("encode");
    zero(&mut zero_cluster, OFF_CLUSTER..OFF_CLUSTER + 16);
    assert_eq!(
        error(PublicationPointer::decode(&zero_cluster, shard())),
        PublicationError::CorruptRecord
    );

    let mut zero_index = initial.encode().expect("encode");
    zero(&mut zero_index, OFF_INDEX..OFF_INDEX + 8);
    assert_eq!(
        error(PublicationPointer::decode(&zero_index, shard())),
        PublicationError::CorruptRecord
    );

    let mut zero_revision = initial.encode().expect("encode");
    set_u64(&mut zero_revision, OFF_REVISION, 0);
    assert_eq!(
        error(PublicationPointer::decode(&zero_revision, shard())),
        PublicationError::CorruptRecord
    );

    let mut zero_recovery = initial.encode().expect("encode");
    set_u64(&mut zero_recovery, OFF_RECOVERY, 0);
    assert_eq!(
        error(PublicationPointer::decode(&zero_recovery, shard())),
        PublicationError::CorruptRecord
    );

    let published = published_pointer();
    let mut zero_publication = published.encode().expect("encode");
    zero(&mut zero_publication, OFF_PUBLICATION_ID);
    assert_eq!(
        error(PublicationPointer::decode(&zero_publication, shard())),
        PublicationError::CorruptRecord
    );

    let mut zero_manifest_length = published.encode().expect("encode");
    set_u64(&mut zero_manifest_length, OFF_MANIFEST_LENGTH, 0);
    assert_eq!(
        error(PublicationPointer::decode(&zero_manifest_length, shard())),
        PublicationError::CorruptRecord
    );

    let mut zero_intent_length = published.encode().expect("encode");
    set_u64(&mut zero_intent_length, OFF_INTENT_LENGTH, 0);
    assert_eq!(
        error(PublicationPointer::decode(&zero_intent_length, shard())),
        PublicationError::CorruptRecord
    );

    let mut impossible_revision = published.encode().expect("encode");
    set_u64(&mut impossible_revision, OFF_REVISION, 2);
    assert_eq!(
        error(PublicationPointer::decode(&impossible_revision, shard())),
        PublicationError::CorruptRecord
    );

    let mut generation_mismatch = published.encode().expect("encode");
    set_u64(&mut generation_mismatch, OFF_COMMITTED_GENERATION, 2);
    assert_eq!(
        error(PublicationPointer::decode(&generation_mismatch, shard())),
        PublicationError::CorruptRecord
    );

    let owner_only = installed_pointer();
    let mut recovering_with_owner = owner_only.encode().expect("encode");
    set_byte(&mut recovering_with_owner, OFF_STATE, 2);
    assert_eq!(
        error(PublicationPointer::decode(&recovering_with_owner, shard())),
        PublicationError::CorruptRecord
    );

    let mut owner_at_revision_one = owner_only.encode().expect("encode");
    set_u64(&mut owner_at_revision_one, OFF_REVISION, 1);
    assert_eq!(
        error(PublicationPointer::decode(&owner_at_revision_one, shard())),
        PublicationError::CorruptRecord
    );

    let mut ownerless_non_initial = initial.encode().expect("encode");
    set_u64(&mut ownerless_non_initial, OFF_REVISION, 2);
    assert_eq!(
        error(PublicationPointer::decode(&ownerless_non_initial, shard())),
        PublicationError::CorruptRecord
    );

    let finished = finished_pointer();
    let mut finished_generation_one = finished.encode().expect("encode");
    set_u64(&mut finished_generation_one, OFF_RECOVERY, 1);
    assert_eq!(
        error(PublicationPointer::decode(
            &finished_generation_one,
            shard()
        )),
        PublicationError::CorruptRecord
    );
}

fn ownerless_committed_record() -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(b"QPUB");
    body.extend_from_slice(&1u16.to_be_bytes());
    body.extend_from_slice(&[0, 0]);
    body.extend_from_slice(&[0x21; 16]);
    body.extend_from_slice(&1u64.to_be_bytes());
    body.extend_from_slice(&0u32.to_be_bytes());
    body.extend_from_slice(&3u64.to_be_bytes());
    body.extend_from_slice(&1u64.to_be_bytes());
    body.push(1);
    body.push(0);
    body.push(0);
    body.push(1);
    body.extend_from_slice(&1u64.to_be_bytes());
    let digest = ContentDigest::sha256_v1(b"abc");
    body.push(1);
    body.extend_from_slice(&3u64.to_be_bytes());
    body.extend_from_slice(digest.as_bytes());
    body.extend_from_slice(&[0xab; 16]);
    body.push(1);
    body.extend_from_slice(&3u64.to_be_bytes());
    body.extend_from_slice(digest.as_bytes());
    let integrity = test_checksum(&body);
    body.extend_from_slice(&integrity);
    body
}

#[test]
fn c7_every_optional_combination_is_valid_or_rejected() {
    // (operation, owner, committed) reachable combinations.
    let combinations = [
        PublicationPointer::initial(shard()),
        {
            let pointer = PublicationPointer::initial(shard());
            let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
            changed(pointer.begin_recovery(pointer.revision(), shard(), recovery(1), operation))
        },
        installed_pointer(),
        owner_after_recovery_without_commit_pointer(),
        published_pointer(),
        recovering_pointer(),
        max_option_pointer(),
    ];
    let mut seen = HashSet::new();
    for pointer in combinations {
        let flags = (
            pointer.recovery_operation().is_some(),
            pointer.owner().is_some(),
            pointer.committed().is_some(),
        );
        assert!(
            seen.insert(flags),
            "duplicate optional combination {flags:?}"
        );
        roundtrip(pointer);
    }
    assert_eq!(seen.len(), 7);
    assert!(!seen.contains(&(false, false, true)));

    // The eighth combination cannot be constructed or decoded.
    assert_eq!(
        error(PublicationPointer::from_parts(
            shard(),
            revision(3),
            recovery(1),
            PointerState::Normal,
            None,
            None,
            Some(candidate(1, b"abc", 0xab, b"abc")),
        )),
        PublicationError::InvalidInput
    );
    assert_eq!(
        error(PublicationPointer::decode(
            &ownerless_committed_record(),
            shard()
        )),
        PublicationError::CorruptRecord
    );
}

#[test]
fn c8_record_contains_no_provider_or_alternate_current_encoding() {
    let encoded = PublicationPointer::initial(shard())
        .encode()
        .expect("encode");
    let lossy = String::from_utf8_lossy(&encoded);
    for forbidden in ["CURRENT", "etag", "ETag", "s3://", "http", "/", "provider"] {
        assert!(!lossy.contains(forbidden), "must not encode {forbidden:?}");
    }
    assert!(
        pointer_key(shard())
            .expect("key")
            .as_str()
            .ends_with("/authority/CURRENT")
    );
}

#[test]
fn validation_rejects_impossible_structural_states() {
    let operation_one_to_two = RecoveryOperationId::from_source(recovery(1)).unwrap();
    let owner_one = owner();

    assert_eq!(
        error(PublicationPointer::from_parts(
            shard(),
            revision(2),
            recovery(1),
            PointerState::Normal,
            Some(operation_one_to_two),
            None,
            None,
        )),
        PublicationError::InvalidInput
    );
    assert_eq!(
        error(PublicationPointer::from_parts(
            shard(),
            revision(2),
            recovery(1),
            PointerState::Recovering,
            None,
            None,
            None,
        )),
        PublicationError::InvalidInput
    );
    assert_eq!(
        error(PublicationPointer::from_parts(
            shard(),
            revision(3),
            recovery(2),
            PointerState::Normal,
            None,
            None,
            None,
        )),
        PublicationError::InvalidInput
    );
    assert_eq!(
        error(PublicationPointer::from_parts(
            shard(),
            revision(3),
            recovery(3),
            PointerState::Normal,
            Some(operation_one_to_two),
            None,
            None,
        )),
        PublicationError::InvalidInput
    );
    assert_eq!(
        error(PublicationPointer::from_parts(
            shard(),
            revision(3),
            recovery(2),
            PointerState::Recovering,
            Some(operation_one_to_two),
            Some(owner_one),
            None,
        )),
        PublicationError::InvalidInput
    );
    assert_eq!(
        error(PublicationPointer::from_parts(
            shard(),
            revision(3),
            recovery(2),
            PointerState::Normal,
            Some(operation_one_to_two),
            Some(owner_one),
            None,
        )),
        PublicationError::InvalidInput
    );
    assert_eq!(
        error(PublicationPointer::from_parts(
            shard(),
            revision(1),
            recovery(1),
            PointerState::Normal,
            None,
            Some(owner_one),
            None,
        )),
        PublicationError::InvalidInput
    );
    assert_eq!(
        error(PublicationPointer::from_parts(
            shard(),
            revision(1),
            recovery(2),
            PointerState::Recovering,
            Some(operation_one_to_two),
            None,
            None,
        )),
        PublicationError::InvalidInput
    );
    assert_eq!(
        error(PublicationPointer::from_parts(
            shard(),
            revision(2),
            recovery(2),
            PointerState::Normal,
            Some(operation_one_to_two),
            None,
            None,
        )),
        PublicationError::InvalidInput
    );
    let operation_two_to_three = RecoveryOperationId::from_source(recovery(2)).unwrap();
    assert_eq!(
        error(PublicationPointer::from_parts(
            shard(),
            revision(3),
            recovery(3),
            PointerState::Recovering,
            Some(operation_two_to_three),
            None,
            None,
        )),
        PublicationError::InvalidInput
    );
    assert_eq!(
        error(PublicationPointer::from_parts(
            shard(),
            revision(2),
            recovery(1),
            PointerState::Normal,
            None,
            Some(owner_one),
            Some(candidate(1, b"m", 1, b"i")),
        )),
        PublicationError::InvalidInput
    );

    let huge = RecoveryGeneration::new(u64::MAX).unwrap();
    let huge_operation = RecoveryOperationId::from_source(recovery(u64::MAX - 1)).unwrap();
    assert_eq!(
        error(PublicationPointer::from_parts(
            shard(),
            revision(u64::MAX),
            huge,
            PointerState::Normal,
            Some(huge_operation),
            None,
            None,
        )),
        PublicationError::LimitExceeded
    );
}

#[test]
fn t1_owner_installation_preserves_committed_descriptor() {
    let initial = PublicationPointer::initial(shard());
    let first = owner();
    let pointer = changed(initial.install_owner(initial.revision(), shard(), recovery(1), first));
    assert_eq!(pointer.revision().get(), 2);
    assert_eq!(pointer.owner(), Some(first));
    assert_eq!(pointer.committed(), None);
    assert_eq!(pointer.recovery_operation(), None);

    let committed = candidate(1, b"manifest-1", 0xaa, b"intent-1");
    let pointer = changed(pointer.publish_generation(
        pointer.revision(),
        shard(),
        recovery(1),
        first,
        None,
        committed,
    ));
    assert_eq!(pointer.revision().get(), 3);
    assert_eq!(pointer.committed(), Some(committed));

    let second = owner_with(2, 2, 2, 1);
    let pointer = changed(pointer.install_owner(pointer.revision(), shard(), recovery(1), second));
    assert_eq!(pointer.revision().get(), 4);
    assert_eq!(pointer.owner(), Some(second));
    assert_eq!(pointer.committed(), Some(committed));
    assert_eq!(pointer.recovery_generation().get(), 1);
    assert_eq!(pointer.recovery_operation(), None);
}

#[test]
fn t2_publication_requires_exact_base_and_successor_generation() {
    let pointer = installed_pointer();
    let first = candidate(1, b"manifest-1", 0xaa, b"intent-1");
    let pointer = changed(pointer.publish_generation(
        pointer.revision(),
        shard(),
        recovery(1),
        owner(),
        None,
        first,
    ));
    assert_eq!(pointer.revision().get(), 3);
    assert_eq!(pointer.committed(), Some(first));

    let second = candidate(2, b"manifest-2", 0xbb, b"intent-2");
    let pointer = changed(pointer.publish_generation(
        pointer.revision(),
        shard(),
        recovery(1),
        owner(),
        Some(first),
        second,
    ));
    assert_eq!(pointer.revision().get(), 4);
    assert_eq!(pointer.committed(), Some(second));

    let third = candidate(3, b"manifest-3", 0xcc, b"intent-3");
    assert_eq!(
        error(pointer.publish_generation(
            pointer.revision(),
            shard(),
            recovery(1),
            owner(),
            None,
            third,
        )),
        PublicationError::BaseMismatch
    );
}

#[test]
fn t3_transitions_reject_wrong_shard_owner_recovery_revision_base_and_generation() {
    let pointer = published_pointer();
    let next = candidate(2, b"manifest-2", 0xbb, b"intent-2");
    let other_owner = owner_with(2, 2, 2, 1);

    assert_eq!(
        error(pointer.publish_generation(
            pointer.revision(),
            shard_with(0x21, 1, 1),
            recovery(1),
            owner(),
            pointer.committed(),
            next,
        )),
        PublicationError::WrongShard
    );
    assert_eq!(
        error(pointer.publish_generation(
            pointer.revision(),
            shard(),
            recovery(1),
            other_owner,
            pointer.committed(),
            next,
        )),
        PublicationError::OwnerMismatch
    );
    assert_eq!(
        error(pointer.publish_generation(
            pointer.revision(),
            shard(),
            recovery(2),
            owner(),
            pointer.committed(),
            next,
        )),
        PublicationError::RecoveryMismatch
    );
    assert_eq!(
        error(pointer.publish_generation(
            revision(2),
            shard(),
            recovery(1),
            owner(),
            pointer.committed(),
            next,
        )),
        PublicationError::RevisionMismatch
    );
    assert_eq!(
        error(pointer.publish_generation(
            pointer.revision(),
            shard(),
            recovery(1),
            owner(),
            None,
            next,
        )),
        PublicationError::BaseMismatch
    );
    let skipped = candidate(3, b"manifest-3", 0xcc, b"intent-3");
    assert_eq!(
        error(pointer.publish_generation(
            pointer.revision(),
            shard(),
            recovery(1),
            owner(),
            pointer.committed(),
            skipped,
        )),
        PublicationError::GenerationMismatch
    );

    let installed = installed_pointer();
    assert_eq!(
        error(installed.install_owner(
            installed.revision(),
            shard_with(0x21, 1, 1),
            recovery(1),
            owner_with(2, 2, 2, 1),
        )),
        PublicationError::WrongShard
    );
    assert_eq!(
        error(installed.install_owner(
            installed.revision(),
            shard(),
            recovery(2),
            owner_with(2, 2, 2, 2),
        )),
        PublicationError::RecoveryMismatch
    );
    assert_eq!(
        error(installed.install_owner(revision(1), shard(), recovery(1), owner_with(2, 2, 2, 1),)),
        PublicationError::RevisionMismatch
    );

    let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
    assert_eq!(
        error(installed.begin_recovery(
            installed.revision(),
            shard_with(0x21, 1, 1),
            recovery(1),
            operation,
        )),
        PublicationError::WrongShard
    );
    assert_eq!(
        error(installed.begin_recovery(
            installed.revision(),
            shard(),
            recovery(1),
            RecoveryOperationId::from_source(recovery(2)).unwrap(),
        )),
        PublicationError::OperationMismatch
    );
    assert_eq!(
        error(installed.begin_recovery(revision(1), shard(), recovery(1), operation,)),
        PublicationError::RevisionMismatch
    );

    let recovering = recovering_pointer();
    assert_eq!(
        error(recovering.finish_recovery(
            recovering.revision(),
            shard_with(0x21, 1, 1),
            recovering.recovery_operation().unwrap(),
        )),
        PublicationError::WrongShard
    );
    assert_eq!(
        error(recovering.finish_recovery(
            recovering.revision(),
            shard(),
            RecoveryOperationId::from_source(recovery(2)).unwrap(),
        )),
        PublicationError::RecoveryMismatch
    );
    assert_eq!(
        error(recovering.finish_recovery(
            revision(1),
            shard(),
            recovering.recovery_operation().unwrap(),
        )),
        PublicationError::RevisionMismatch
    );
}

#[test]
fn t4_recovery_preserves_fields_and_fences_old_grants() {
    let pointer = published_pointer();
    let committed = pointer.committed();
    assert_eq!(
        committed,
        Some(candidate(1, b"manifest-1", 0xaa, b"intent-1"))
    );
    let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
    let pointer =
        changed(pointer.begin_recovery(pointer.revision(), shard(), recovery(1), operation));
    assert_eq!(pointer.revision().get(), 4);
    assert_eq!(pointer.recovery_generation().get(), 2);
    assert_eq!(pointer.state(), PointerState::Recovering);
    assert_eq!(pointer.recovery_operation(), Some(operation));
    assert_eq!(pointer.owner(), None);
    assert_eq!(pointer.committed(), committed);

    let old_grant = owner_with(9, 9, 99, 1);
    assert_eq!(
        error(pointer.install_owner(pointer.revision(), shard(), recovery(1), old_grant,)),
        PublicationError::InvalidState
    );
    assert_eq!(
        error(pointer.publish_generation(
            pointer.revision(),
            shard(),
            recovery(1),
            old_grant,
            committed,
            candidate(2, b"manifest-2", 0xbb, b"intent-2"),
        )),
        PublicationError::InvalidState
    );

    let pointer = changed(pointer.finish_recovery(pointer.revision(), shard(), operation));
    assert_eq!(pointer.revision().get(), 5);
    assert_eq!(pointer.recovery_generation().get(), 2);
    assert_eq!(pointer.state(), PointerState::Normal);
    assert_eq!(pointer.recovery_operation(), Some(operation));
    assert_eq!(pointer.owner(), None);
    assert_eq!(pointer.committed(), committed);

    assert_eq!(
        error(pointer.install_owner(
            pointer.revision(),
            shard(),
            recovery(1),
            owner_with(9, 9, 99, 1),
        )),
        PublicationError::RecoveryMismatch
    );

    let fresh = owner_with(1, 1, 1, 2);
    let pointer = changed(pointer.install_owner(pointer.revision(), shard(), recovery(2), fresh));
    assert_eq!(pointer.owner(), Some(fresh));
    assert_eq!(pointer.committed(), committed);
    assert_eq!(pointer.recovery_operation(), Some(operation));
}

#[test]
fn t5_counter_exhaustion_fails_without_mutating_the_pointer() {
    assert_eq!(
        error(revision(u64::MAX).checked_next()),
        PublicationError::LimitExceeded
    );
    assert_eq!(
        error(recovery(u64::MAX).checked_next()),
        PublicationError::LimitExceeded
    );
    assert_eq!(
        error(epoch(u64::MAX).checked_next()),
        PublicationError::LimitExceeded
    );
    assert_eq!(
        error(generation(u64::MAX).checked_next()),
        PublicationError::LimitExceeded
    );

    let operation_one_to_two = RecoveryOperationId::from_source(recovery(1)).unwrap();
    let at_max_revision = PublicationPointer::from_parts(
        shard(),
        revision(u64::MAX),
        recovery(2),
        PointerState::Normal,
        Some(operation_one_to_two),
        None,
        None,
    )
    .expect("valid structural pointer");
    let before = at_max_revision.encode().expect("encode");
    assert_eq!(
        error(at_max_revision.install_owner(
            at_max_revision.revision(),
            shard(),
            recovery(2),
            owner_with(1, 1, 1, 2),
        )),
        PublicationError::LimitExceeded
    );
    assert_eq!(at_max_revision.encode().expect("encode"), before);

    let max_generation = u64::MAX - 2;
    let at_max_generation = PublicationPointer::from_parts(
        shard(),
        revision(u64::MAX),
        recovery(1),
        PointerState::Normal,
        None,
        Some(owner()),
        Some(candidate(max_generation, b"m", 1, b"i")),
    )
    .expect("valid structural pointer");
    let committed = at_max_generation.committed();
    let before = at_max_generation.encode().expect("encode");
    assert_eq!(
        error(at_max_generation.publish_generation(
            at_max_generation.revision(),
            shard(),
            recovery(1),
            owner(),
            committed,
            candidate(max_generation + 1, b"n", 2, b"j"),
        )),
        PublicationError::LimitExceeded
    );
    assert_eq!(at_max_generation.encode().expect("encode"), before);
}

#[test]
fn t6_same_epoch_conflict_and_lower_epoch_rejection() {
    let pointer = installed_pointer();
    let competing = owner_with(2, 2, 1, 1);
    assert_eq!(
        error(pointer.install_owner(pointer.revision(), shard(), recovery(1), competing,)),
        PublicationError::OwnerConflict
    );
    let before = pointer.encode().expect("encode");
    assert_eq!(pointer.encode().expect("encode"), before);

    let higher = owner_with(3, 3, 2, 1);
    let pointer = changed(pointer.install_owner(pointer.revision(), shard(), recovery(1), higher));
    let lower = owner_with(4, 4, 1, 1);
    assert_eq!(
        error(pointer.install_owner(pointer.revision(), shard(), recovery(1), lower,)),
        PublicationError::EpochNotIncreasing
    );
}

#[test]
fn t7_barrier_retains_publication_and_forbids_publication_while_recovering() {
    let pointer = published_pointer();
    let committed = pointer.committed();
    let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
    let pointer =
        changed(pointer.begin_recovery(pointer.revision(), shard(), recovery(1), operation));
    assert_eq!(pointer.committed(), committed);
    assert_eq!(
        error(pointer.publish_generation(
            pointer.revision(),
            shard(),
            recovery(2),
            owner(),
            committed,
            candidate(2, b"manifest-2", 0xbb, b"intent-2"),
        )),
        PublicationError::InvalidState
    );
    let pointer = changed(pointer.finish_recovery(pointer.revision(), shard(), operation));
    assert_eq!(pointer.committed(), committed);
}

#[test]
fn t8_revision_is_one_plus_changes_and_counters_never_decrease() {
    let mut pointer = PublicationPointer::initial(shard());
    let mut changes: u64 = 0;
    let mut recovery_floor = pointer.recovery_generation().get();

    let first = owner();
    pointer = changed(pointer.install_owner(pointer.revision(), shard(), recovery(1), first));
    changes += 1;
    assert_eq!(pointer.revision().get(), 1 + changes);

    let mut next_generation = 1u64;
    pointer = changed(pointer.publish_generation(
        pointer.revision(),
        shard(),
        recovery(1),
        first,
        None,
        candidate(next_generation, b"manifest-1", 0xaa, b"intent-1"),
    ));
    changes += 1;
    assert_eq!(pointer.revision().get(), 1 + changes);
    let mut committed_floor = next_generation;

    for cycle in 0..4u8 {
        let source = pointer.recovery_generation();
        let operation = RecoveryOperationId::from_source(source).unwrap();
        pointer = changed(pointer.begin_recovery(pointer.revision(), shard(), source, operation));
        changes += 1;
        assert_eq!(pointer.revision().get(), 1 + changes);
        assert!(pointer.recovery_generation().get() >= recovery_floor);
        recovery_floor = pointer.recovery_generation().get();

        pointer = changed(pointer.finish_recovery(pointer.revision(), shard(), operation));
        changes += 1;
        assert_eq!(pointer.revision().get(), 1 + changes);

        let fresh_recovery = pointer.recovery_generation();
        let fresh_owner = owner_with(1, 1, 1, fresh_recovery.get());
        pointer = changed(pointer.install_owner(
            pointer.revision(),
            shard(),
            fresh_recovery,
            fresh_owner,
        ));
        changes += 1;
        assert_eq!(pointer.revision().get(), 1 + changes);

        let base = pointer.committed();
        next_generation = match base {
            Some(base) => base.generation().checked_next().unwrap().get(),
            None => 1,
        };
        pointer = changed(pointer.publish_generation(
            pointer.revision(),
            shard(),
            fresh_recovery,
            fresh_owner,
            base,
            candidate(
                next_generation,
                format!("manifest-{cycle}").as_bytes(),
                cycle + 1,
                b"intent",
            ),
        ));
        changes += 1;
        assert_eq!(pointer.revision().get(), 1 + changes);
        assert!(pointer.committed().unwrap().generation().get() >= committed_floor);
        committed_floor = pointer.committed().unwrap().generation().get();
    }
}

#[test]
fn begin_recovery_rejects_a_new_barrier_while_recovering_or_from_a_stale_source() {
    let recovering = recovering_pointer();
    let next_operation = RecoveryOperationId::from_source(recovery(2)).unwrap();
    assert_eq!(
        error(recovering.begin_recovery(
            recovering.revision(),
            shard(),
            recovery(2),
            next_operation,
        )),
        PublicationError::InvalidState
    );

    let finished = finished_pointer();
    let newer_operation = RecoveryOperationId::from_source(recovery(3)).unwrap();
    assert_eq!(
        error(finished.begin_recovery(finished.revision(), shard(), recovery(3), newer_operation,)),
        PublicationError::RecoveryMismatch
    );
}

#[test]
fn n1_exact_owner_reinstall_is_unchanged_even_with_stale_revision() {
    let pointer = installed_pointer();
    let before = pointer.encode().expect("encode");
    unchanged(pointer.install_owner(revision(1), shard(), recovery(1), owner()));
    unchanged(pointer.install_owner(pointer.revision(), shard(), recovery(1), owner()));
    assert_eq!(pointer.encode().expect("encode"), before);
}

#[test]
fn n2_matching_begin_retry_is_unchanged_until_a_later_owner() {
    let recovering = recovering_pointer();
    let operation = recovering.recovery_operation().unwrap();
    unchanged(recovering.begin_recovery(revision(1), shard(), recovery(1), operation));

    let finished = finished_pointer();
    unchanged(finished.begin_recovery(revision(1), shard(), recovery(1), operation));

    let installed = owner_after_recovery_pointer();
    assert_eq!(
        error(installed.begin_recovery(revision(1), shard(), recovery(1), operation,)),
        PublicationError::InvalidState
    );
}

#[test]
fn n3_matching_finish_retry_is_unchanged_until_a_later_owner() {
    let finished = finished_pointer();
    let operation = finished.recovery_operation().unwrap();
    unchanged(finished.finish_recovery(revision(1), shard(), operation));

    let installed = owner_after_recovery_pointer();
    assert_eq!(
        error(installed.finish_recovery(installed.revision(), shard(), operation,)),
        PublicationError::InvalidState
    );
}

#[test]
fn n4_repeated_publish_is_never_reported_as_a_pure_noop() {
    let pointer = published_pointer();
    let same_candidate = pointer.committed().unwrap();
    assert_eq!(
        error(pointer.publish_generation(
            pointer.revision(),
            shard(),
            recovery(1),
            owner(),
            pointer.committed(),
            same_candidate,
        )),
        PublicationError::GenerationMismatch
    );
    assert_eq!(
        error(pointer.publish_generation(
            pointer.revision(),
            shard(),
            recovery(1),
            owner(),
            None,
            same_candidate,
        )),
        PublicationError::BaseMismatch
    );
    assert_eq!(
        error(pointer.publish_generation(
            revision(1),
            shard(),
            recovery(1),
            owner(),
            pointer.committed(),
            same_candidate,
        )),
        PublicationError::RevisionMismatch
    );
}

#[test]
fn error_display_is_stable_and_nonempty() {
    let variants = [
        PublicationError::InvalidInput,
        PublicationError::LimitExceeded,
        PublicationError::InvalidKey,
        PublicationError::RecordTooLarge,
        PublicationError::UnsupportedFormat,
        PublicationError::CorruptRecord,
        PublicationError::ChecksumMismatch,
        PublicationError::WrongShard,
        PublicationError::RevisionMismatch,
        PublicationError::InvalidState,
        PublicationError::RecoveryMismatch,
        PublicationError::OwnerMismatch,
        PublicationError::OwnerConflict,
        PublicationError::EpochNotIncreasing,
        PublicationError::BaseMismatch,
        PublicationError::GenerationMismatch,
        PublicationError::OperationMismatch,
    ];
    for variant in variants {
        assert!(!variant.to_string().is_empty());
    }
    assert_eq!(PublicationError::WrongShard.to_string(), "wrong shard");
}
