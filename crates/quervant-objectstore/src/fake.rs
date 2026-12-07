//! A deterministic, stateful in-memory [`ObjectStore`] with fault injection.
//!
//! The fake models only the capabilities it advertises. Mutating operations are
//! serialized by a mutex and contain no `await`, so same-key concurrent calls
//! observe a genuinely atomic operation. Faults are one-shot and injected at
//! real operation boundaries, never via timing races.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use crate::capability::ObjectStoreCapabilities;
use crate::contract::{
    ConditionalObjectStore, ConditionalWriteError, ObjectStore, ObjectVersion, VersionIdentity,
    VersionedObject,
};
use crate::digest::{ContentDescriptor, ContentDigest};
use crate::error::ObjectStoreError;
use crate::key::ObjectKey;
use crate::transfer::{ByteRange, ObjectMetadata, PutOutcome, PutPrecondition, TransferLimits};

/// A deterministic failure injected at a real fake-store boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FaultKind {
    /// Fail before storing anything.
    BeforeWrite,
    /// Fail partway through a write, storing nothing (models an incomplete
    /// transfer that must not expose a complete object).
    MidWrite,
    /// Store the object, then fail before acknowledging (uncertain outcome).
    AfterCommitBeforeAck,
    /// Interrupt a read.
    ReadInterrupt,
    /// Return bytes that do not match their stored digest.
    CorruptRead,
    /// Time out.
    Timeout,
    /// Fail a delete.
    DeleteFailure,
    /// Reject a conditional operation as unsupported.
    UnsupportedConditional,
}

#[derive(Debug)]
struct StoredObject {
    bytes: Vec<u8>,
    digest: ContentDigest,
    version: u64,
}

#[derive(Debug, Default)]
struct State {
    objects: HashMap<ObjectKey, StoredObject>,
    put_faults: VecDeque<FaultKind>,
    put_fault_at: Option<(u64, FaultKind)>,
    get_faults: VecDeque<FaultKind>,
    head_faults: VecDeque<FaultKind>,
    delete_faults: VecDeque<FaultKind>,
    conditional_read_faults: VecDeque<FaultKind>,
    conditional_write_faults: VecDeque<FaultKind>,
    put_calls: u64,
    get_calls: u64,
    delete_calls: u64,
    versioned_read_calls: u64,
    conditional_write_calls: u64,
    next_version: u64,
}

/// A deterministic stateful fake object store.
#[derive(Debug)]
pub struct FakeObjectStore {
    capabilities: ObjectStoreCapabilities,
    identity: VersionIdentity,
    state: Mutex<State>,
}

impl FakeObjectStore {
    /// Create a fake advertising `capabilities`.
    #[must_use]
    pub fn new(capabilities: ObjectStoreCapabilities) -> Self {
        Self {
            capabilities,
            identity: VersionIdentity::new(),
            state: Mutex::new(State::default()),
        }
    }

    /// Create a fake with the immutable-object baseline capabilities.
    #[must_use]
    pub fn immutable() -> Self {
        Self::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE)
    }

    /// Queue a one-shot fault for the next [`ObjectStore::put`].
    pub fn set_put_fault(&self, fault: FaultKind) {
        self.state
            .lock()
            .expect("fake lock")
            .put_faults
            .push_back(fault);
    }

    /// Queue a fault for the `call_index`-th (1-based) [`ObjectStore::put`].
    ///
    /// Used by deterministic multi-object publication tests to target a named
    /// object (for example the `CURRENT` publication).
    pub fn set_put_fault_at(&self, call_index: u64, fault: FaultKind) {
        self.state.lock().expect("fake lock").put_fault_at = Some((call_index, fault));
    }

    /// Queue a one-shot fault for the next [`ObjectStore::get`].
    pub fn set_get_fault(&self, fault: FaultKind) {
        self.state
            .lock()
            .expect("fake lock")
            .get_faults
            .push_back(fault);
    }

    /// Queue a one-shot fault for the next [`ObjectStore::head`].
    pub fn set_head_fault(&self, fault: FaultKind) {
        self.state
            .lock()
            .expect("fake lock")
            .head_faults
            .push_back(fault);
    }

    /// Queue a one-shot fault for the next [`ObjectStore::delete`].
    pub fn set_delete_fault(&self, fault: FaultKind) {
        self.state
            .lock()
            .expect("fake lock")
            .delete_faults
            .push_back(fault);
    }

    /// Queue a one-shot fault for the next
    /// [`ConditionalObjectStore::read_versioned`].
    pub fn set_conditional_read_fault(&self, fault: FaultKind) {
        self.state
            .lock()
            .expect("fake lock")
            .conditional_read_faults
            .push_back(fault);
    }

    /// Queue a one-shot fault for the next conditional create or compare-and-swap.
    pub fn set_conditional_write_fault(&self, fault: FaultKind) {
        self.state
            .lock()
            .expect("fake lock")
            .conditional_write_faults
            .push_back(fault);
    }

    /// Insert bytes directly, bypassing fault injection (test fixture helper).
    pub fn insert_raw(&self, key: &ObjectKey, bytes: &[u8]) -> ContentDescriptor {
        let descriptor = ContentDescriptor::of(bytes);
        let mut state = self.state.lock().expect("fake lock");
        let version = allocate_version(&mut state).expect("fake version space exhausted");
        state.objects.insert(
            key.clone(),
            StoredObject {
                bytes: bytes.to_vec(),
                digest: descriptor.digest,
                version,
            },
        );
        descriptor
    }

    /// Return a copy of an object's bytes, if present.
    #[must_use]
    pub fn object(&self, key: &ObjectKey) -> Option<Vec<u8>> {
        self.state
            .lock()
            .expect("fake lock")
            .objects
            .get(key)
            .map(|object| object.bytes.clone())
    }

    /// Whether an object exists.
    #[must_use]
    pub fn contains(&self, key: &ObjectKey) -> bool {
        self.state
            .lock()
            .expect("fake lock")
            .objects
            .contains_key(key)
    }

    /// Number of completed `get` calls so far.
    #[must_use]
    pub fn get_calls(&self) -> u64 {
        self.state.lock().expect("fake lock").get_calls
    }

    /// Number of completed `put` calls so far.
    #[must_use]
    pub fn put_calls(&self) -> u64 {
        self.state.lock().expect("fake lock").put_calls
    }

    /// Number of completed `delete` calls so far.
    #[must_use]
    pub fn delete_calls(&self) -> u64 {
        self.state.lock().expect("fake lock").delete_calls
    }

    /// Number of `read_versioned` calls so far.
    #[must_use]
    pub fn versioned_read_calls(&self) -> u64 {
        self.state.lock().expect("fake lock").versioned_read_calls
    }

    /// Number of validated conditional-write attempts so far.
    #[must_use]
    pub fn conditional_write_calls(&self) -> u64 {
        self.state
            .lock()
            .expect("fake lock")
            .conditional_write_calls
    }

    /// Reset the operation counters (test helper).
    pub fn reset_counters(&self) {
        let mut state = self.state.lock().expect("fake lock");
        state.put_calls = 0;
        state.get_calls = 0;
        state.delete_calls = 0;
        state.versioned_read_calls = 0;
        state.conditional_write_calls = 0;
    }
}

fn allocate_version(state: &mut State) -> Result<u64, ObjectStoreError> {
    let version = state
        .next_version
        .checked_add(1)
        .ok_or_else(|| ObjectStoreError::Backend {
            detail: "fake storage version space exhausted".to_owned(),
        })?;
    state.next_version = version;
    Ok(version)
}

fn validate_content(
    expected: &ContentDescriptor,
    body: &[u8],
    limits: &TransferLimits,
) -> Result<(), ObjectStoreError> {
    let actual_length = body.len() as u64;
    if actual_length != expected.length {
        return Err(ObjectStoreError::LengthMismatch {
            expected: expected.length,
            actual: actual_length,
        });
    }
    if actual_length > limits.max_bytes {
        return Err(ObjectStoreError::LimitExceeded {
            limit: limits.max_bytes,
            requested: actual_length,
        });
    }
    let actual_digest = ContentDigest::sha256_v1(body);
    if actual_digest != expected.digest {
        return Err(ObjectStoreError::IntegrityMismatch {
            expected: expected.digest,
            actual: actual_digest,
        });
    }
    Ok(())
}

fn apply_put(
    state: &mut State,
    key: &ObjectKey,
    expected: &ContentDescriptor,
    body: &[u8],
    precondition: PutPrecondition,
) -> Result<PutOutcome, ObjectStoreError> {
    let actual_length = body.len() as u64;
    if actual_length != expected.length {
        return Err(ObjectStoreError::LengthMismatch {
            expected: expected.length,
            actual: actual_length,
        });
    }
    let actual_digest = ContentDigest::sha256_v1(body);
    if actual_digest != expected.digest {
        return Err(ObjectStoreError::IntegrityMismatch {
            expected: expected.digest,
            actual: actual_digest,
        });
    }

    match precondition {
        PutPrecondition::IfAbsent => {
            if let Some(existing) = state.objects.get(key) {
                if existing.digest == expected.digest
                    && existing.bytes.len() as u64 == expected.length
                {
                    Ok(PutOutcome::AlreadyPresent)
                } else {
                    Err(ObjectStoreError::Conflict { key: key.clone() })
                }
            } else {
                let version = allocate_version(state)?;
                state.objects.insert(
                    key.clone(),
                    StoredObject {
                        bytes: body.to_vec(),
                        digest: expected.digest,
                        version,
                    },
                );
                Ok(PutOutcome::Created)
            }
        }
        PutPrecondition::IfMatch(digest) => match state.objects.get(key) {
            Some(existing) if existing.digest == digest => {
                let version = allocate_version(state)?;
                state.objects.insert(
                    key.clone(),
                    StoredObject {
                        bytes: body.to_vec(),
                        digest: expected.digest,
                        version,
                    },
                );
                Ok(PutOutcome::Created)
            }
            _ => Err(ObjectStoreError::PreconditionFailed { key: key.clone() }),
        },
    }
}

impl ObjectStore for FakeObjectStore {
    fn capabilities(&self) -> ObjectStoreCapabilities {
        self.capabilities
    }

    async fn put(
        &self,
        key: &ObjectKey,
        expected: &ContentDescriptor,
        body: &[u8],
        precondition: PutPrecondition,
        limits: &TransferLimits,
    ) -> Result<PutOutcome, ObjectStoreError> {
        let limits = *limits;
        {
            if body.len() as u64 > limits.max_bytes {
                return Err(ObjectStoreError::LimitExceeded {
                    limit: limits.max_bytes,
                    requested: body.len() as u64,
                });
            }

            match precondition {
                PutPrecondition::IfAbsent if !self.capabilities.atomic_create_if_absent => {
                    return Err(ObjectStoreError::UnsupportedCapability {
                        capability: "atomic_create_if_absent",
                    });
                }
                PutPrecondition::IfMatch(_) if !self.capabilities.conditional_replace => {
                    return Err(ObjectStoreError::UnsupportedCapability {
                        capability: "conditional_replace",
                    });
                }
                _ => {}
            }

            let mut state = self.state.lock().expect("fake lock");
            state.put_calls += 1;
            let scheduled = match state.put_fault_at {
                Some((call, fault)) if call == state.put_calls => Some(fault),
                _ => None,
            };
            match scheduled.or_else(|| state.put_faults.pop_front()) {
                Some(FaultKind::BeforeWrite | FaultKind::MidWrite) => {
                    return Err(ObjectStoreError::Backend {
                        detail: "injected put failure".to_string(),
                    });
                }
                Some(FaultKind::Timeout) => return Err(ObjectStoreError::Timeout),
                Some(FaultKind::UnsupportedConditional) => {
                    return Err(ObjectStoreError::UnsupportedCapability {
                        capability: "conditional_replace",
                    });
                }
                Some(FaultKind::AfterCommitBeforeAck) => {
                    apply_put(&mut state, key, expected, body, precondition)?;
                    return Err(ObjectStoreError::Timeout);
                }
                _ => {}
            }

            apply_put(&mut state, key, expected, body, precondition)
        }
    }

    async fn get(
        &self,
        key: &ObjectKey,
        range: Option<ByteRange>,
        limits: &TransferLimits,
    ) -> Result<Vec<u8>, ObjectStoreError> {
        let limits = *limits;
        {
            let mut state = self.state.lock().expect("fake lock");
            state.get_calls += 1;

            if let Some(fault) = state.get_faults.pop_front() {
                match fault {
                    FaultKind::ReadInterrupt => {
                        return Err(ObjectStoreError::Backend {
                            detail: "injected read interrupt".to_string(),
                        });
                    }
                    FaultKind::Timeout => return Err(ObjectStoreError::Timeout),
                    FaultKind::CorruptRead => {
                        let mut bytes =
                            state
                                .objects
                                .get(key)
                                .map(|object| object.bytes.clone())
                                .ok_or_else(|| ObjectStoreError::NotFound { key: key.clone() })?;
                        if let Some(byte) = bytes.first_mut() {
                            *byte ^= 0xff;
                        }
                        return Ok(bytes);
                    }
                    _ => {}
                }
            }

            let object = state
                .objects
                .get(key)
                .ok_or_else(|| ObjectStoreError::NotFound { key: key.clone() })?;

            match range {
                Some(range) => {
                    if range.length == 0 {
                        return Err(ObjectStoreError::InvalidRange {
                            offset: range.offset,
                            length: range.length,
                            object_length: Some(object.bytes.len() as u64),
                        });
                    }
                    let end = range.end().ok_or(ObjectStoreError::InvalidRange {
                        offset: range.offset,
                        length: range.length,
                        object_length: Some(object.bytes.len() as u64),
                    })?;
                    if range.length > limits.max_bytes {
                        return Err(ObjectStoreError::LimitExceeded {
                            limit: limits.max_bytes,
                            requested: range.length,
                        });
                    }
                    if !self.capabilities.range_read {
                        return Err(ObjectStoreError::UnsupportedCapability {
                            capability: "range_read",
                        });
                    }
                    if end > object.bytes.len() as u64 {
                        return Err(ObjectStoreError::InvalidRange {
                            offset: range.offset,
                            length: range.length,
                            object_length: Some(object.bytes.len() as u64),
                        });
                    }
                    Ok(object.bytes[range.offset as usize..end as usize].to_vec())
                }
                None => {
                    if object.bytes.len() as u64 > limits.max_bytes {
                        return Err(ObjectStoreError::LimitExceeded {
                            limit: limits.max_bytes,
                            requested: object.bytes.len() as u64,
                        });
                    }
                    Ok(object.bytes.clone())
                }
            }
        }
    }

    async fn head(&self, key: &ObjectKey) -> Result<ObjectMetadata, ObjectStoreError> {
        {
            let mut state = self.state.lock().expect("fake lock");
            if let Some(FaultKind::Timeout) = state.head_faults.pop_front() {
                return Err(ObjectStoreError::Timeout);
            }
            state
                .objects
                .get(key)
                .map(|object| {
                    ObjectMetadata::new(key.clone(), object.bytes.len() as u64, object.digest)
                })
                .ok_or_else(|| ObjectStoreError::NotFound { key: key.clone() })
        }
    }

    async fn delete(&self, key: &ObjectKey) -> Result<(), ObjectStoreError> {
        {
            let mut state = self.state.lock().expect("fake lock");
            state.delete_calls += 1;
            if let Some(FaultKind::DeleteFailure) = state.delete_faults.pop_front() {
                return Err(ObjectStoreError::Backend {
                    detail: "injected delete failure".to_string(),
                });
            }
            state.objects.remove(key);
            Ok(())
        }
    }
}

fn apply_create(
    state: &mut State,
    key: &ObjectKey,
    expected: &ContentDescriptor,
    body: &[u8],
) -> Result<(), ConditionalWriteError> {
    if state.objects.contains_key(key) {
        return Err(ConditionalWriteError::Conflict);
    }
    let version = allocate_version(state).map_err(ConditionalWriteError::Rejected)?;
    state.objects.insert(
        key.clone(),
        StoredObject {
            bytes: body.to_vec(),
            digest: expected.digest,
            version,
        },
    );
    Ok(())
}

fn apply_compare_and_swap(
    state: &mut State,
    key: &ObjectKey,
    expected_version: u64,
    expected: &ContentDescriptor,
    body: &[u8],
) -> Result<(), ConditionalWriteError> {
    match state.objects.get(key) {
        Some(existing) if existing.version == expected_version => {}
        _ => return Err(ConditionalWriteError::Conflict),
    }
    let version = allocate_version(state).map_err(ConditionalWriteError::Rejected)?;
    state.objects.insert(
        key.clone(),
        StoredObject {
            bytes: body.to_vec(),
            digest: expected.digest,
            version,
        },
    );
    Ok(())
}

impl ConditionalObjectStore for FakeObjectStore {
    async fn read_versioned(
        &self,
        key: &ObjectKey,
        limits: &TransferLimits,
    ) -> Result<VersionedObject, ObjectStoreError> {
        if !self.capabilities.conditional_versioned_update {
            return Err(ObjectStoreError::UnsupportedCapability {
                capability: "conditional_versioned_update",
            });
        }
        let limits = *limits;
        let mut state = self.state.lock().expect("fake lock");
        state.versioned_read_calls += 1;
        let fault = state.conditional_read_faults.pop_front();
        match fault {
            Some(FaultKind::ReadInterrupt) => {
                return Err(ObjectStoreError::Backend {
                    detail: "injected versioned read interrupt".to_owned(),
                });
            }
            Some(FaultKind::Timeout) => return Err(ObjectStoreError::Timeout),
            Some(FaultKind::UnsupportedConditional) => {
                return Err(ObjectStoreError::UnsupportedCapability {
                    capability: "conditional_versioned_update",
                });
            }
            _ => {}
        }
        let object = state
            .objects
            .get(key)
            .ok_or_else(|| ObjectStoreError::NotFound { key: key.clone() })?;
        if object.bytes.len() as u64 > limits.max_bytes {
            return Err(ObjectStoreError::LimitExceeded {
                limit: limits.max_bytes,
                requested: object.bytes.len() as u64,
            });
        }
        if matches!(fault, Some(FaultKind::CorruptRead)) {
            return Err(ObjectStoreError::IntegrityMismatch {
                expected: object.digest,
                actual: ContentDigest::sha256_v1(b"fake-corrupt-versioned-read"),
            });
        }
        Ok(VersionedObject {
            bytes: object.bytes.clone(),
            version: ObjectVersion::fake(&self.identity, key, object.version),
        })
    }

    async fn create_if_absent(
        &self,
        key: &ObjectKey,
        content: &ContentDescriptor,
        body: &[u8],
        limits: &TransferLimits,
    ) -> Result<(), ConditionalWriteError> {
        if !self.capabilities.conditional_versioned_update {
            return Err(ConditionalWriteError::Rejected(
                ObjectStoreError::UnsupportedCapability {
                    capability: "conditional_versioned_update",
                },
            ));
        }
        validate_content(content, body, limits).map_err(ConditionalWriteError::Rejected)?;
        let mut state = self.state.lock().expect("fake lock");
        state.conditional_write_calls += 1;
        let fault = state.conditional_write_faults.pop_front();
        match fault {
            Some(FaultKind::BeforeWrite | FaultKind::MidWrite) => {
                return Err(ConditionalWriteError::Rejected(ObjectStoreError::Backend {
                    detail: "injected conditional create failure".to_owned(),
                }));
            }
            Some(FaultKind::Timeout) => {
                return Err(ConditionalWriteError::OutcomeUnknown(
                    ObjectStoreError::Timeout,
                ));
            }
            Some(FaultKind::UnsupportedConditional) => {
                return Err(ConditionalWriteError::Rejected(
                    ObjectStoreError::UnsupportedCapability {
                        capability: "conditional_versioned_update",
                    },
                ));
            }
            Some(FaultKind::AfterCommitBeforeAck) => {
                return match apply_create(&mut state, key, content, body) {
                    Ok(()) => Err(ConditionalWriteError::OutcomeUnknown(
                        ObjectStoreError::Timeout,
                    )),
                    Err(error) => Err(error),
                };
            }
            _ => {}
        }
        apply_create(&mut state, key, content, body)
    }

    async fn compare_and_swap(
        &self,
        key: &ObjectKey,
        expected_version: &ObjectVersion,
        content: &ContentDescriptor,
        body: &[u8],
        limits: &TransferLimits,
    ) -> Result<(), ConditionalWriteError> {
        if !self.capabilities.conditional_versioned_update {
            return Err(ConditionalWriteError::Rejected(
                ObjectStoreError::UnsupportedCapability {
                    capability: "conditional_versioned_update",
                },
            ));
        }
        validate_content(content, body, limits).map_err(ConditionalWriteError::Rejected)?;
        let Some((instance, token_key, token_version)) = expected_version.fake_parts() else {
            return Err(ConditionalWriteError::Rejected(
                ObjectStoreError::InvalidVersion { key: key.clone() },
            ));
        };
        if instance != &self.identity || token_key != key {
            return Err(ConditionalWriteError::Rejected(
                ObjectStoreError::InvalidVersion { key: key.clone() },
            ));
        }
        let mut state = self.state.lock().expect("fake lock");
        state.conditional_write_calls += 1;
        let fault = state.conditional_write_faults.pop_front();
        match fault {
            Some(FaultKind::BeforeWrite | FaultKind::MidWrite) => {
                return Err(ConditionalWriteError::Rejected(ObjectStoreError::Backend {
                    detail: "injected conditional swap failure".to_owned(),
                }));
            }
            Some(FaultKind::Timeout) => {
                return Err(ConditionalWriteError::OutcomeUnknown(
                    ObjectStoreError::Timeout,
                ));
            }
            Some(FaultKind::UnsupportedConditional) => {
                return Err(ConditionalWriteError::Rejected(
                    ObjectStoreError::UnsupportedCapability {
                        capability: "conditional_versioned_update",
                    },
                ));
            }
            Some(FaultKind::AfterCommitBeforeAck) => {
                return match apply_compare_and_swap(&mut state, key, token_version, content, body) {
                    Ok(()) => Err(ConditionalWriteError::OutcomeUnknown(
                        ObjectStoreError::Timeout,
                    )),
                    Err(error) => Err(error),
                };
            }
            _ => {}
        }
        apply_compare_and_swap(&mut state, key, token_version, content, body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::block_on;

    fn key(name: &str) -> ObjectKey {
        ObjectKey::parse(name).unwrap()
    }

    fn limits() -> TransferLimits {
        TransferLimits::new(1024)
    }

    #[test]
    fn put_get_head_delete_round_trip() {
        let store = FakeObjectStore::immutable();
        let key = key("a/1");
        let body = b"hello";
        let descriptor = ContentDescriptor::of(body);
        assert_eq!(
            block_on(store.put(
                &key,
                &descriptor,
                body,
                PutPrecondition::IfAbsent,
                &limits()
            ))
            .unwrap(),
            PutOutcome::Created
        );
        assert_eq!(block_on(store.get(&key, None, &limits())).unwrap(), body);
        let metadata = block_on(store.head(&key)).unwrap();
        assert_eq!(metadata.length, 5);
        assert_eq!(metadata.digest, descriptor.digest);
        assert!(store.contains(&key));
        block_on(store.delete(&key)).unwrap();
        assert!(!store.contains(&key));
        assert!(matches!(
            block_on(store.head(&key)).unwrap_err(),
            ObjectStoreError::NotFound { .. }
        ));
    }

    #[test]
    fn idempotent_and_conflicting_puts() {
        let store = FakeObjectStore::immutable();
        let key = key("a/1");
        let first = ContentDescriptor::of(b"one");
        let second = ContentDescriptor::of(b"two");
        assert_eq!(
            block_on(store.put(&key, &first, b"one", PutPrecondition::IfAbsent, &limits()))
                .unwrap(),
            PutOutcome::Created
        );
        assert_eq!(
            block_on(store.put(&key, &first, b"one", PutPrecondition::IfAbsent, &limits()))
                .unwrap(),
            PutOutcome::AlreadyPresent
        );
        assert!(matches!(
            block_on(store.put(&key, &second, b"two", PutPrecondition::IfAbsent, &limits()))
                .unwrap_err(),
            ObjectStoreError::Conflict { .. }
        ));
        assert_eq!(store.object(&key).unwrap(), b"one");
    }

    #[test]
    fn put_rejects_identity_mismatch() {
        let store = FakeObjectStore::immutable();
        let key = key("a/1");
        let wrong_length = ContentDescriptor::new(99, ContentDigest::sha256_v1(b"hello"));
        assert!(matches!(
            block_on(store.put(
                &key,
                &wrong_length,
                b"hello",
                PutPrecondition::IfAbsent,
                &limits()
            ))
            .unwrap_err(),
            ObjectStoreError::LengthMismatch { .. }
        ));
        let wrong_digest = ContentDescriptor::new(5, ContentDigest::sha256_v1(b"other"));
        assert!(matches!(
            block_on(store.put(
                &key,
                &wrong_digest,
                b"hello",
                PutPrecondition::IfAbsent,
                &limits()
            ))
            .unwrap_err(),
            ObjectStoreError::IntegrityMismatch { .. }
        ));
        assert!(!store.contains(&key));
    }

    #[test]
    fn capability_gating_fails_closed() {
        let store = FakeObjectStore::new(ObjectStoreCapabilities::NONE);
        let key = key("a/1");
        let descriptor = ContentDescriptor::of(b"x");
        assert!(matches!(
            block_on(store.put(
                &key,
                &descriptor,
                b"x",
                PutPrecondition::IfAbsent,
                &limits()
            ))
            .unwrap_err(),
            ObjectStoreError::UnsupportedCapability { .. }
        ));
    }

    #[test]
    fn conditional_replace_is_separate_capability() {
        let store = FakeObjectStore::immutable();
        let key = key("a/1");
        let descriptor = ContentDescriptor::of(b"x");
        assert!(matches!(
            block_on(store.put(
                &key,
                &descriptor,
                b"x",
                PutPrecondition::IfMatch(ContentDigest::sha256_v1(b"old")),
                &limits()
            ))
            .unwrap_err(),
            ObjectStoreError::UnsupportedCapability {
                capability: "conditional_replace"
            }
        ));
    }

    #[test]
    fn ranged_get_returns_exact_bytes() {
        let store = FakeObjectStore::immutable();
        let key = key("a/1");
        store.insert_raw(&key, b"0123456789");
        assert_eq!(
            block_on(store.get(&key, Some(ByteRange::new(2, 3)), &limits())).unwrap(),
            b"234"
        );
        assert!(
            block_on(store.get(&key, Some(ByteRange::new(10, 0)), &limits()))
                .unwrap_err()
                .to_string()
                .contains("invalid byte range")
        );
        assert!(matches!(
            block_on(store.get(&key, Some(ByteRange::new(8, 5)), &limits())).unwrap_err(),
            ObjectStoreError::InvalidRange { .. }
        ));
        assert!(matches!(
            block_on(store.get(&key, Some(ByteRange::new(u64::MAX, 1)), &limits())).unwrap_err(),
            ObjectStoreError::InvalidRange { .. }
        ));
    }

    #[test]
    fn range_requires_capability_and_budget() {
        let store = FakeObjectStore::new(ObjectStoreCapabilities {
            atomic_create_if_absent: true,
            range_read: false,
            ..ObjectStoreCapabilities::NONE
        });
        let key = key("a/1");
        store.insert_raw(&key, b"0123456789");
        assert!(matches!(
            block_on(store.get(&key, Some(ByteRange::new(0, 2)), &limits())).unwrap_err(),
            ObjectStoreError::UnsupportedCapability {
                capability: "range_read"
            }
        ));
        let tiny = TransferLimits::new(2);
        assert!(matches!(
            block_on(store.get(&key, Some(ByteRange::new(0, 3)), &tiny)).unwrap_err(),
            ObjectStoreError::LimitExceeded { .. }
        ));
    }

    #[test]
    fn whole_get_respects_limit() {
        let store = FakeObjectStore::immutable();
        let key = key("a/1");
        store.insert_raw(&key, b"0123456789");
        assert!(matches!(
            block_on(store.get(&key, None, &TransferLimits::new(3))).unwrap_err(),
            ObjectStoreError::LimitExceeded { .. }
        ));
    }

    #[test]
    fn fault_stages() {
        let store = FakeObjectStore::immutable();
        let key = key("a/1");
        let descriptor = ContentDescriptor::of(b"x");

        store.set_put_fault(FaultKind::BeforeWrite);
        assert!(matches!(
            block_on(store.put(
                &key,
                &descriptor,
                b"x",
                PutPrecondition::IfAbsent,
                &limits()
            ))
            .unwrap_err(),
            ObjectStoreError::Backend { .. }
        ));
        assert!(!store.contains(&key));

        store.set_put_fault(FaultKind::MidWrite);
        assert!(
            block_on(store.put(
                &key,
                &descriptor,
                b"x",
                PutPrecondition::IfAbsent,
                &limits()
            ))
            .is_err()
        );
        assert!(!store.contains(&key));

        store.set_put_fault(FaultKind::AfterCommitBeforeAck);
        assert!(matches!(
            block_on(store.put(
                &key,
                &descriptor,
                b"x",
                PutPrecondition::IfAbsent,
                &limits()
            ))
            .unwrap_err(),
            ObjectStoreError::Timeout
        ));
        assert!(store.contains(&key));

        store.set_get_fault(FaultKind::CorruptRead);
        let corrupted = block_on(store.get(&key, None, &limits())).unwrap();
        assert_ne!(corrupted, b"x");

        store.set_get_fault(FaultKind::ReadInterrupt);
        assert!(block_on(store.get(&key, None, &limits())).is_err());

        store.set_delete_fault(FaultKind::DeleteFailure);
        assert!(block_on(store.delete(&key)).is_err());
    }

    #[test]
    fn counters_and_insert_raw() {
        let store = FakeObjectStore::immutable();
        let key = key("a/1");
        let descriptor = store.insert_raw(&key, b"x");
        assert_eq!(descriptor.length, 1);
        assert_eq!(store.put_calls(), 0);
        assert_eq!(store.get_calls(), 0);
        block_on(store.get(&key, None, &limits())).unwrap();
        assert_eq!(store.get_calls(), 1);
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
        version: &ObjectVersion,
        body: &[u8],
    ) -> Result<(), ConditionalWriteError> {
        block_on(store.compare_and_swap(
            key,
            version,
            &ContentDescriptor::of(body),
            body,
            &limits(),
        ))
    }

    #[test]
    fn conditional_capability_fails_closed() {
        let store = FakeObjectStore::immutable();
        let key = key("a/1");
        let descriptor = ContentDescriptor::of(b"x");
        assert!(matches!(
            block_on(store.read_versioned(&key, &limits())).unwrap_err(),
            ObjectStoreError::UnsupportedCapability {
                capability: "conditional_versioned_update"
            }
        ));
        assert!(matches!(
            block_on(store.create_if_absent(&key, &descriptor, b"x", &limits())).unwrap_err(),
            ConditionalWriteError::Rejected(ObjectStoreError::UnsupportedCapability {
                capability: "conditional_versioned_update"
            })
        ));
    }

    #[test]
    fn storage_version_changes_on_every_mutation() {
        let store = conditional_store();
        let key = key("a/1");
        store.insert_raw(&key, b"rev-1");
        let first = read(&store, &key);
        assert_eq!(first.bytes, b"rev-1");

        let mut state = store.state.lock().expect("fake lock");
        state.next_version = state.next_version.max(1);
        drop(state);
        assert_eq!(
            block_on(store.put(
                &key,
                &ContentDescriptor::of(b"rev-1"),
                b"rev-1",
                PutPrecondition::IfAbsent,
                &limits()
            ))
            .unwrap(),
            PutOutcome::AlreadyPresent
        );
        assert_eq!(read(&store, &key).version, first.version);

        block_on(store.put(
            &key,
            &ContentDescriptor::of(b"rev-2"),
            b"rev-2",
            PutPrecondition::IfMatch(ContentDigest::sha256_v1(b"rev-1")),
            &limits(),
        ))
        .unwrap();
        let replaced = read(&store, &key);
        assert_ne!(replaced.version, first.version);

        block_on(store.delete(&key)).unwrap();
        store.insert_raw(&key, b"rev-2");
        let recreated = read(&store, &key);
        assert_ne!(recreated.version, replaced.version);
    }

    #[test]
    fn strict_create_rejects_identical_existing_bytes() {
        let store = conditional_store();
        let key = key("a/1");
        create(&store, &key, b"rev-1").unwrap();
        let observed = read(&store, &key);
        assert!(matches!(
            create(&store, &key, b"rev-1").unwrap_err(),
            ConditionalWriteError::Conflict
        ));
        let after = read(&store, &key);
        assert_eq!(after.bytes, observed.bytes);
        assert_eq!(after.version, observed.version);
    }

    #[test]
    fn compare_and_swap_requires_exact_instance_key_and_version() {
        let store = conditional_store();
        let other = conditional_store();
        let primary = key("a/1");
        let other_key = key("a/2");
        create(&store, &primary, b"rev-1").unwrap();
        create(&other, &primary, b"rev-1").unwrap();
        create(&store, &other_key, b"rev-1").unwrap();
        let token = read(&store, &primary).version;
        let foreign_instance = read(&other, &primary).version;
        let foreign_key = read(&store, &other_key).version;

        for token in [&foreign_instance, &foreign_key] {
            assert!(matches!(
                swap(&store, &primary, token, b"rev-2").unwrap_err(),
                ConditionalWriteError::Rejected(ObjectStoreError::InvalidVersion { .. })
            ));
        }
        assert_eq!(read(&store, &primary).bytes, b"rev-1");

        swap(&store, &primary, &token, b"rev-2").unwrap();
        assert_eq!(read(&store, &primary).bytes, b"rev-2");
        assert!(matches!(
            swap(&store, &primary, &token, b"rev-3").unwrap_err(),
            ConditionalWriteError::Conflict
        ));
        assert_eq!(read(&store, &primary).bytes, b"rev-2");
    }

    #[test]
    fn compare_and_swap_absent_object_is_conflict() {
        let store = conditional_store();
        let key = key("a/1");
        create(&store, &key, b"rev-1").unwrap();
        let token = read(&store, &key).version;
        block_on(store.delete(&key)).unwrap();
        assert!(matches!(
            swap(&store, &key, &token, b"rev-2").unwrap_err(),
            ConditionalWriteError::Conflict
        ));
        assert!(!store.contains(&key));
    }

    #[test]
    fn conditional_read_faults_return_no_token() {
        let store = conditional_store();
        let key = key("a/1");
        store.insert_raw(&key, b"rev-1");
        store.set_conditional_read_fault(FaultKind::CorruptRead);
        assert!(matches!(
            block_on(store.read_versioned(&key, &limits())).unwrap_err(),
            ObjectStoreError::IntegrityMismatch { .. }
        ));
        store.set_conditional_read_fault(FaultKind::ReadInterrupt);
        assert!(block_on(store.read_versioned(&key, &limits())).is_err());
        assert!(matches!(
            block_on(store.read_versioned(&key, &TransferLimits::new(2))).unwrap_err(),
            ObjectStoreError::LimitExceeded { .. }
        ));
    }

    #[test]
    fn conditional_write_faults_distinguish_outcomes_without_retry() {
        let store = conditional_store();
        let key = key("a/1");
        store.set_conditional_write_fault(FaultKind::BeforeWrite);
        assert!(matches!(
            create(&store, &key, b"rev-1").unwrap_err(),
            ConditionalWriteError::Rejected(ObjectStoreError::Backend { .. })
        ));
        assert_eq!(store.conditional_write_calls(), 1);
        assert!(!store.contains(&key));

        store.set_conditional_write_fault(FaultKind::MidWrite);
        assert!(matches!(
            create(&store, &key, b"rev-1").unwrap_err(),
            ConditionalWriteError::Rejected(ObjectStoreError::Backend { .. })
        ));
        assert!(!store.contains(&key));

        store.set_conditional_write_fault(FaultKind::Timeout);
        assert!(matches!(
            create(&store, &key, b"rev-1").unwrap_err(),
            ConditionalWriteError::OutcomeUnknown(ObjectStoreError::Timeout)
        ));
        assert!(!store.contains(&key));

        store.set_conditional_write_fault(FaultKind::AfterCommitBeforeAck);
        assert!(matches!(
            create(&store, &key, b"rev-1").unwrap_err(),
            ConditionalWriteError::OutcomeUnknown(ObjectStoreError::Timeout)
        ));
        assert_eq!(store.object(&key).unwrap(), b"rev-1");

        let token = read(&store, &key).version;
        store.set_conditional_write_fault(FaultKind::AfterCommitBeforeAck);
        assert!(matches!(
            swap(&store, &key, &token, b"rev-2").unwrap_err(),
            ConditionalWriteError::OutcomeUnknown(ObjectStoreError::Timeout)
        ));
        assert_eq!(store.object(&key).unwrap(), b"rev-2");
        assert_eq!(store.conditional_write_calls(), 5);
    }

    #[test]
    fn version_exhaustion_rejects_without_mutation() {
        let store = conditional_store();
        let absent = key("a/absent");
        let existing = key("a/existing");
        store.insert_raw(&existing, b"rev-0");
        let token = read(&store, &existing).version;
        {
            let mut state = store.state.lock().expect("fake lock");
            state.next_version = u64::MAX;
        }

        let descriptor = ContentDescriptor::of(b"rev-1");
        assert!(matches!(
            block_on(store.create_if_absent(&absent, &descriptor, b"rev-1", &limits()))
                .unwrap_err(),
            ConditionalWriteError::Rejected(ObjectStoreError::Backend { .. })
        ));
        assert!(!store.contains(&absent));
        assert!(matches!(
            swap(&store, &existing, &token, b"rev-1").unwrap_err(),
            ConditionalWriteError::Rejected(ObjectStoreError::Backend { .. })
        ));
        assert_eq!(store.object(&existing).unwrap(), b"rev-0");
    }
}
