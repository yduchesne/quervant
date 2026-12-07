//! D04-A C1–C6: provider-neutral conditional-update contract.
//!
//! The oracle is the expected byte image plus a fresh observation after each
//! terminal result. Tokens are opaque and are never reconstructed from
//! production internals; equality and rejection are observed through the public
//! contract only.

use std::future::Future;
use std::sync::{Arc, Barrier};
use std::task::{Context, Poll};

use quervant_objectstore::{
    ConditionalObjectStore, ConditionalWriteError, ContentDescriptor, ContentDigest,
    FakeObjectStore, FaultKind, ObjectKey, ObjectStore, ObjectStoreCapabilities, ObjectStoreError,
    PutOutcome, PutPrecondition, TransferLimits, VersionedObject,
};

const REV_1: &[u8] = b"d04-a revision 000001";
const REV_2: &[u8] = b"d04-a revision 000002";
const REV_3: &[u8] = b"d04-a revision 000003";

fn block_on<F: Future>(future: F) -> F::Output {
    let mut context = Context::from_waker(std::task::Waker::noop());
    let mut future = Box::pin(future);
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(value) => return value,
            Poll::Pending => std::thread::yield_now(),
        }
    }
}

fn object_key(name: &str) -> ObjectKey {
    ObjectKey::parse(name).unwrap()
}

fn limits() -> TransferLimits {
    TransferLimits::new(4096)
}

fn conditional_store() -> FakeObjectStore {
    FakeObjectStore::new(
        ObjectStoreCapabilities::IMMUTABLE_BASELINE
            .with_conditional_replace(true)
            .with_conditional_versioned_update(true),
    )
}

fn read(store: &FakeObjectStore, key: &ObjectKey) -> VersionedObject {
    block_on(store.read_versioned(key, &limits())).unwrap()
}

fn create(
    store: &FakeObjectStore,
    key: &ObjectKey,
    body: &[u8],
) -> Result<(), ConditionalWriteError> {
    block_on(store.create_if_absent(key, &ContentDescriptor::of(body), body, &limits()))
}

fn swap(
    store: &FakeObjectStore,
    key: &ObjectKey,
    version: &quervant_objectstore::ObjectVersion,
    body: &[u8],
) -> Result<(), ConditionalWriteError> {
    block_on(store.compare_and_swap(key, version, &ContentDescriptor::of(body), body, &limits()))
}

// C1: a versioned read returns bounded bytes and a token from one observation;
// a missing object is NotFound.
#[test]
fn c01_versioned_read_is_coherent_and_absent_is_not_found() {
    let store = conditional_store();
    let key = object_key("d04/c1");
    store.insert_raw(&key, REV_1);

    let first = read(&store, &key);
    assert_eq!(first.bytes, REV_1);
    let second = read(&store, &key);
    assert_eq!(second.bytes, REV_1);
    assert_eq!(first.version, second.version);
    assert_eq!(format!("{:?}", first.version), "ObjectVersion(<redacted>)");

    assert!(matches!(
        block_on(store.read_versioned(&object_key("d04/missing"), &limits())).unwrap_err(),
        ObjectStoreError::NotFound { .. }
    ));
    assert_eq!(read(&store, &key).bytes, REV_1);
}

// C2: tokens are bound to the adapter instance and exact key; stale tokens are
// rejected after a distinct newer image is installed.
#[test]
fn c02_tokens_are_namespace_and_key_bound_and_stale_tokens_fail() {
    let store = conditional_store();
    let other = conditional_store();
    let primary = object_key("d04/c2/primary");
    let sibling = object_key("d04/c2/sibling");
    create(&store, &primary, REV_1).unwrap();
    create(&other, &primary, REV_1).unwrap();
    create(&store, &sibling, REV_1).unwrap();

    let token = read(&store, &primary).version;
    let foreign_namespace = read(&other, &primary).version;
    let foreign_key = read(&store, &sibling).version;

    for candidate in [&foreign_namespace, &foreign_key] {
        assert!(matches!(
            swap(&store, &primary, candidate, REV_2).unwrap_err(),
            ConditionalWriteError::Rejected(ObjectStoreError::InvalidVersion { .. })
        ));
    }
    assert_eq!(read(&store, &primary).bytes, REV_1);

    swap(&store, &primary, &token, REV_2).unwrap();
    assert_eq!(read(&store, &primary).bytes, REV_2);
    assert!(matches!(
        swap(&store, &primary, &token, REV_3).unwrap_err(),
        ConditionalWriteError::Conflict
    ));
    assert_eq!(read(&store, &primary).bytes, REV_2);
}

// C3: strict create has exactly one winner; identical existing bytes conflict.
#[test]
fn c03_strict_create_conflicts_on_any_existing_object() {
    let store = conditional_store();
    let key = object_key("d04/c3");
    create(&store, &key, REV_1).unwrap();
    let observed = read(&store, &key);

    assert!(matches!(
        create(&store, &key, REV_1).unwrap_err(),
        ConditionalWriteError::Conflict
    ));
    assert!(matches!(
        create(&store, &key, REV_2).unwrap_err(),
        ConditionalWriteError::Conflict
    ));
    let after = read(&store, &key);
    assert_eq!(after.bytes, REV_1);
    assert_eq!(after.version, observed.version);

    create(&store, &object_key("d04/c3-other"), REV_2).unwrap();
}

// C4: one exact-token swap succeeds; competing and stale tokens cannot install
// an older image. A separately submitted loser token remains conflicted.
#[test]
fn c04_exact_token_cas_has_at_most_one_winner() {
    for _ in 0..16 {
        let store = Arc::new(conditional_store());
        let key = object_key("d04/c4/race");
        create(&store, &key, REV_1).unwrap();
        let token = read(&store, &key).version;
        let barrier = Arc::new(Barrier::new(2));
        let mut handles = Vec::new();
        for candidate in [REV_2, REV_3] {
            let store = Arc::clone(&store);
            let key = key.clone();
            let token = token.clone();
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                // Exercise the `Arc<S>` forwarding impl as well.
                block_on(store.compare_and_swap(
                    &key,
                    &token,
                    &ContentDescriptor::of(candidate),
                    candidate,
                    &limits(),
                ))
            }));
        }
        let outcomes: Vec<_> = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect();
        let wins = outcomes.iter().filter(|result| result.is_ok()).count();
        let conflicts = outcomes
            .iter()
            .filter(|result| matches!(result, Err(ConditionalWriteError::Conflict)))
            .count();
        assert_eq!(wins, 1);
        assert_eq!(conflicts, 1);

        let winner = read(&store, &key);
        assert!(winner.bytes == REV_2 || winner.bytes == REV_3);
        assert!(matches!(
            swap(&store, &key, &token, REV_1).unwrap_err(),
            ConditionalWriteError::Conflict
        ));
        assert_eq!(read(&store, &key).bytes, winner.bytes);
    }
}

// C5: confirmed application, definite conflict, definite non-application and
// uncertain submission stay distinct; the fake performs no hidden retry.
#[test]
fn c05_write_outcomes_remain_distinct_without_hidden_retry() {
    let store = conditional_store();
    let key = object_key("d04/c5");
    create(&store, &key, REV_1).unwrap();
    assert_eq!(store.conditional_write_calls(), 1);

    let bad_length = ContentDescriptor::new(999, ContentDigest::sha256_v1(REV_2));
    assert!(matches!(
        block_on(store.create_if_absent(&key, &bad_length, REV_2, &limits())).unwrap_err(),
        ConditionalWriteError::Rejected(ObjectStoreError::LengthMismatch { .. })
    ));
    assert_eq!(store.conditional_write_calls(), 1);

    let fresh = object_key("d04/c5/faults");
    store.set_conditional_write_fault(FaultKind::BeforeWrite);
    assert!(matches!(
        create(&store, &fresh, REV_1).unwrap_err(),
        ConditionalWriteError::Rejected(ObjectStoreError::Backend { .. })
    ));
    assert_eq!(store.conditional_write_calls(), 2);
    assert!(!store.contains(&fresh));

    store.set_conditional_write_fault(FaultKind::Timeout);
    assert!(matches!(
        create(&store, &fresh, REV_1).unwrap_err(),
        ConditionalWriteError::OutcomeUnknown(ObjectStoreError::Timeout)
    ));
    assert!(!store.contains(&fresh));

    store.set_conditional_write_fault(FaultKind::AfterCommitBeforeAck);
    assert!(matches!(
        create(&store, &fresh, REV_1).unwrap_err(),
        ConditionalWriteError::OutcomeUnknown(ObjectStoreError::Timeout)
    ));
    assert_eq!(store.object(&fresh).unwrap(), REV_1);

    let token = read(&store, &key).version;
    swap(&store, &key, &token, REV_2).unwrap();
    assert!(matches!(
        swap(&store, &key, &token, REV_3).unwrap_err(),
        ConditionalWriteError::Conflict
    ));
    assert_eq!(read(&store, &key).bytes, REV_2);

    let next = read(&store, &key).version;
    store.insert_raw(&key, REV_1);
    assert!(matches!(
        swap(&store, &key, &next, REV_3).unwrap_err(),
        ConditionalWriteError::Conflict
    ));
    assert_eq!(read(&store, &key).bytes, REV_1);
}

// C6: descriptor, limit and transfer-integrity checks fail closed at empty,
// exact-limit and over-limit sizes and never expose a partial token.
#[test]
fn c06_limits_descriptors_and_read_integrity_fail_closed() {
    let store = conditional_store();
    let empty = object_key("d04/c6/empty");
    create(&store, &empty, b"").unwrap();
    let empty_read = block_on(store.read_versioned(&empty, &TransferLimits::new(0))).unwrap();
    assert!(empty_read.bytes.is_empty());

    let exact = object_key("d04/c6/exact");
    create(&store, &exact, b"1234").unwrap();
    let exact_read = block_on(store.read_versioned(&exact, &TransferLimits::new(4))).unwrap();
    assert_eq!(exact_read.bytes, b"1234");
    assert!(matches!(
        block_on(store.read_versioned(&exact, &TransferLimits::new(3))).unwrap_err(),
        ObjectStoreError::LimitExceeded { .. }
    ));

    let over = object_key("d04/c6/over");
    let descriptor = ContentDescriptor::of(b"12345");
    assert!(matches!(
        block_on(store.create_if_absent(&over, &descriptor, b"12345", &TransferLimits::new(4)))
            .unwrap_err(),
        ConditionalWriteError::Rejected(ObjectStoreError::LimitExceeded { .. })
    ));
    assert!(!store.contains(&over));

    let bad_digest = ContentDescriptor::new(4, ContentDigest::sha256_v1(b"other"));
    assert!(matches!(
        block_on(store.create_if_absent(&over, &bad_digest, b"1234", &limits())).unwrap_err(),
        ConditionalWriteError::Rejected(ObjectStoreError::IntegrityMismatch { .. })
    ));
    assert!(!store.contains(&over));

    store.set_conditional_read_fault(FaultKind::CorruptRead);
    assert!(matches!(
        block_on(store.read_versioned(&exact, &limits())).unwrap_err(),
        ObjectStoreError::IntegrityMismatch { .. }
    ));
    store.set_conditional_read_fault(FaultKind::ReadInterrupt);
    assert!(block_on(store.read_versioned(&exact, &limits())).is_err());

    let token = read(&store, &exact).version;
    let short_descriptor = ContentDescriptor::of(b"1234");
    assert!(matches!(
        block_on(store.compare_and_swap(&exact, &token, &short_descriptor, b"12345", &limits()))
            .unwrap_err(),
        ConditionalWriteError::Rejected(ObjectStoreError::LengthMismatch { .. })
    ));
    assert_eq!(read(&store, &exact).bytes, b"1234");
}

#[test]
fn legacy_immutable_api_remains_unchanged() {
    let store = FakeObjectStore::immutable();
    let key = object_key("d04/legacy");
    let descriptor = ContentDescriptor::of(REV_1);
    assert_eq!(
        block_on(store.put(
            &key,
            &descriptor,
            REV_1,
            PutPrecondition::IfAbsent,
            &limits()
        ))
        .unwrap(),
        PutOutcome::Created
    );
    assert_eq!(block_on(store.get(&key, None, &limits())).unwrap(), REV_1);
    assert_eq!(
        block_on(store.head(&key)).unwrap().length,
        REV_1.len() as u64
    );
}

// Arc<S> forwarding: shared ownership must reach the same observable state for
// both the immutable and conditional traits.
#[test]
fn arc_forwarding_preserves_observable_state() {
    let store = Arc::new(conditional_store());
    let key = object_key("d04/arc");
    let descriptor = ContentDescriptor::of(REV_1);

    assert_eq!(
        store.capabilities(),
        ObjectStoreCapabilities::IMMUTABLE_BASELINE
            .with_conditional_replace(true)
            .with_conditional_versioned_update(true)
    );
    assert_eq!(
        block_on(store.put(
            &key,
            &descriptor,
            REV_1,
            PutPrecondition::IfAbsent,
            &limits()
        ))
        .unwrap(),
        PutOutcome::Created
    );
    assert_eq!(block_on(store.get(&key, None, &limits())).unwrap(), REV_1);
    let metadata = block_on(store.head(&key)).unwrap();
    assert_eq!(metadata.key, key);
    assert_eq!(metadata.length, REV_1.len() as u64);
    assert_eq!(metadata.digest, descriptor.digest);

    let conditional_key = object_key("d04/arc/conditional");
    block_on(store.create_if_absent(
        &conditional_key,
        &ContentDescriptor::of(REV_1),
        REV_1,
        &limits(),
    ))
    .unwrap();
    let observed = block_on(store.read_versioned(&conditional_key, &limits())).unwrap();
    assert_eq!(observed.bytes, REV_1);
    block_on(store.compare_and_swap(
        &conditional_key,
        &observed.version,
        &ContentDescriptor::of(REV_2),
        REV_2,
        &limits(),
    ))
    .unwrap();
    assert_eq!(
        block_on(store.read_versioned(&conditional_key, &limits()))
            .unwrap()
            .bytes,
        REV_2
    );

    block_on(store.delete(&key)).unwrap();
    assert!(matches!(
        block_on(store.get(&key, None, &limits())).unwrap_err(),
        ObjectStoreError::NotFound { .. }
    ));
    assert!(matches!(
        block_on(store.read_versioned(&key, &limits())).unwrap_err(),
        ObjectStoreError::NotFound { .. }
    ));
}

#[test]
fn conditional_write_error_displays_and_sources() {
    let conflict = ConditionalWriteError::Conflict;
    assert_eq!(conflict.to_string(), "conditional write conflict");
    assert!(std::error::Error::source(&conflict).is_none());

    let rejected = ConditionalWriteError::Rejected(ObjectStoreError::Timeout);
    assert!(rejected.to_string().contains("conditional write rejected"));
    assert!(std::error::Error::source(&rejected).is_some());

    let unknown = ConditionalWriteError::OutcomeUnknown(ObjectStoreError::Transient {
        detail: "lost response".to_owned(),
    });
    assert!(
        unknown
            .to_string()
            .contains("conditional write outcome unknown")
    );
    assert!(std::error::Error::source(&unknown).is_some());
}

// The immutable fake exercises targeted fault slots, counters and the
// digest-based IfMatch failure path.
#[test]
fn fake_put_fault_targeting_counters_and_if_match_paths() {
    let store = FakeObjectStore::immutable();
    let first = object_key("d04/fault/first");
    let second = object_key("d04/fault/second");
    let third = object_key("d04/fault/third");
    let descriptor = ContentDescriptor::of(REV_1);

    store.set_put_fault_at(2, FaultKind::Timeout);
    assert_eq!(
        block_on(store.put(
            &first,
            &descriptor,
            REV_1,
            PutPrecondition::IfAbsent,
            &limits()
        ))
        .unwrap(),
        PutOutcome::Created
    );
    assert!(matches!(
        block_on(store.put(
            &second,
            &descriptor,
            REV_1,
            PutPrecondition::IfAbsent,
            &limits()
        ))
        .unwrap_err(),
        ObjectStoreError::Timeout
    ));
    assert_eq!(store.put_calls(), 2);
    assert!(!store.contains(&second));

    store.set_put_fault(FaultKind::UnsupportedConditional);
    assert!(matches!(
        block_on(store.put(
            &third,
            &descriptor,
            REV_1,
            PutPrecondition::IfAbsent,
            &limits()
        ))
        .unwrap_err(),
        ObjectStoreError::UnsupportedCapability {
            capability: "conditional_replace"
        }
    ));

    store.set_get_fault(FaultKind::Timeout);
    assert!(matches!(
        block_on(store.get(&first, None, &limits())).unwrap_err(),
        ObjectStoreError::Timeout
    ));
    store.set_get_fault(FaultKind::BeforeWrite);
    assert_eq!(block_on(store.get(&first, None, &limits())).unwrap(), REV_1);

    store.set_head_fault(FaultKind::Timeout);
    assert!(matches!(
        block_on(store.head(&first)).unwrap_err(),
        ObjectStoreError::Timeout
    ));

    store.set_delete_fault(FaultKind::DeleteFailure);
    assert!(matches!(
        block_on(store.delete(&first)).unwrap_err(),
        ObjectStoreError::Backend { .. }
    ));
    assert_eq!(store.delete_calls(), 1);

    // Digest-based IfMatch requires an existing object with the given digest.
    let conditional = FakeObjectStore::new(
        ObjectStoreCapabilities::IMMUTABLE_BASELINE.with_conditional_replace(true),
    );
    assert!(matches!(
        block_on(conditional.put(
            &first,
            &descriptor,
            REV_1,
            PutPrecondition::IfMatch(ContentDigest::sha256_v1(REV_1)),
            &limits()
        ))
        .unwrap_err(),
        ObjectStoreError::PreconditionFailed { .. }
    ));
    conditional.insert_raw(&first, REV_1);
    assert!(matches!(
        block_on(conditional.put(
            &first,
            &ContentDescriptor::of(REV_2),
            REV_2,
            PutPrecondition::IfMatch(ContentDigest::sha256_v1(REV_3)),
            &limits()
        ))
        .unwrap_err(),
        ObjectStoreError::PreconditionFailed { .. }
    ));
    assert_eq!(
        block_on(conditional.put(
            &first,
            &ContentDescriptor::of(REV_2),
            REV_2,
            PutPrecondition::IfMatch(ContentDigest::sha256_v1(REV_1)),
            &limits()
        ))
        .unwrap(),
        PutOutcome::Created
    );
    assert_eq!(conditional.object(&first).unwrap(), REV_2);

    store.reset_counters();
    assert_eq!(store.put_calls(), 0);
    assert_eq!(store.get_calls(), 0);
    assert_eq!(store.delete_calls(), 0);
    assert_eq!(store.versioned_read_calls(), 0);
    assert_eq!(store.conditional_write_calls(), 0);
}

// The conditional fake exercises every injected fault transition and the
// capability gate, with observable state after each outcome.
#[test]
fn fake_conditional_faults_and_capability_gates() {
    let store = conditional_store();
    let key = object_key("d04/faults/conditional");
    create(&store, &key, REV_1).unwrap();
    let token = read(&store, &key).version;

    store.set_conditional_read_fault(FaultKind::Timeout);
    assert!(matches!(
        block_on(store.read_versioned(&key, &limits())).unwrap_err(),
        ObjectStoreError::Timeout
    ));
    store.set_conditional_read_fault(FaultKind::UnsupportedConditional);
    assert!(matches!(
        block_on(store.read_versioned(&key, &limits())).unwrap_err(),
        ObjectStoreError::UnsupportedCapability {
            capability: "conditional_versioned_update"
        }
    ));
    assert!(store.versioned_read_calls() >= 3);

    store.set_conditional_write_fault(FaultKind::UnsupportedConditional);
    assert!(matches!(
        create(&store, &object_key("d04/faults/create"), REV_1).unwrap_err(),
        ConditionalWriteError::Rejected(ObjectStoreError::UnsupportedCapability {
            capability: "conditional_versioned_update"
        })
    ));

    // An uncertain create whose application also fails reports the conflict.
    store.set_conditional_write_fault(FaultKind::AfterCommitBeforeAck);
    assert!(matches!(
        create(&store, &key, REV_2).unwrap_err(),
        ConditionalWriteError::Conflict
    ));
    assert_eq!(read(&store, &key).bytes, REV_1);

    // A capability gate rejects before token inspection in compare-and-swap.
    let unqualified = FakeObjectStore::immutable();
    unqualified.insert_raw(&key, REV_1);
    assert!(matches!(
        block_on(unqualified.compare_and_swap(
            &key,
            &token,
            &ContentDescriptor::of(REV_2),
            REV_2,
            &limits()
        ))
        .unwrap_err(),
        ConditionalWriteError::Rejected(ObjectStoreError::UnsupportedCapability {
            capability: "conditional_versioned_update"
        })
    ));

    store.set_conditional_write_fault(FaultKind::BeforeWrite);
    assert!(matches!(
        swap(&store, &key, &token, REV_2).unwrap_err(),
        ConditionalWriteError::Rejected(ObjectStoreError::Backend { .. })
    ));
    store.set_conditional_write_fault(FaultKind::Timeout);
    assert!(matches!(
        swap(&store, &key, &token, REV_2).unwrap_err(),
        ConditionalWriteError::OutcomeUnknown(ObjectStoreError::Timeout)
    ));
    store.set_conditional_write_fault(FaultKind::UnsupportedConditional);
    assert!(matches!(
        swap(&store, &key, &token, REV_2).unwrap_err(),
        ConditionalWriteError::Rejected(ObjectStoreError::UnsupportedCapability {
            capability: "conditional_versioned_update"
        })
    ));
    assert_eq!(read(&store, &key).bytes, REV_1);

    // An uncertain swap applies the new image and reports unknown.
    store.set_conditional_write_fault(FaultKind::AfterCommitBeforeAck);
    assert!(matches!(
        swap(&store, &key, &token, REV_2).unwrap_err(),
        ConditionalWriteError::OutcomeUnknown(ObjectStoreError::Timeout)
    ));
    assert_eq!(read(&store, &key).bytes, REV_2);

    // An uncertain swap whose token is stale reports the conflict, not unknown.
    store.set_conditional_write_fault(FaultKind::AfterCommitBeforeAck);
    assert!(matches!(
        swap(&store, &key, &token, REV_3).unwrap_err(),
        ConditionalWriteError::Conflict
    ));
    assert_eq!(read(&store, &key).bytes, REV_2);
}
