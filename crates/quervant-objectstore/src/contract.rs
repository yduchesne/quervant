//! The provider-neutral asynchronous [`ObjectStore`] contract.

use std::fmt;
use std::future::Future;
use std::sync::Arc;

use crate::capability::ObjectStoreCapabilities;
use crate::digest::ContentDescriptor;
use crate::error::ObjectStoreError;
use crate::key::ObjectKey;
use crate::transfer::{ByteRange, ObjectMetadata, PutOutcome, PutPrecondition, TransferLimits};

/// A provider-neutral store of immutable objects.
///
/// The trait uses native Rust `async fn`-style futures (RPITIT), so no runtime
/// is required by the contract itself. Implementations must not perform hidden
/// retries; retry and idempotency policy belong to the caller (S16).
pub trait ObjectStore: Send + Sync {
    /// Advertise the capabilities this adapter actually provides.
    fn capabilities(&self) -> ObjectStoreCapabilities;

    /// Store immutable bytes under `key`.
    ///
    /// `expected` is the caller-declared identity of `body`; adapters verify
    /// length and digest before acknowledging creation. A mismatch is a typed
    /// failure and must not create or overwrite an object. An existing
    /// byte-identical object is an idempotent [`PutOutcome::AlreadyPresent`]; a
    /// different object is a typed [`ObjectStoreError::Conflict`].
    fn put(
        &self,
        key: &ObjectKey,
        expected: &ContentDescriptor,
        body: &[u8],
        precondition: PutPrecondition,
        limits: &TransferLimits,
    ) -> impl Future<Output = Result<PutOutcome, ObjectStoreError>> + Send;

    /// Read an object, or exactly one bounded byte range of it.
    ///
    /// `None` requests the whole object. `Some(range)` requires a positive
    /// length, a non-overflowing extent, and the [`ObjectStoreCapabilities::range_read`]
    /// capability; the response contains exactly `range.length` bytes at
    /// `range.offset`. A short, shifted, or full-object response is a typed
    /// error, never partial success.
    fn get(
        &self,
        key: &ObjectKey,
        range: Option<ByteRange>,
        limits: &TransferLimits,
    ) -> impl Future<Output = Result<Vec<u8>, ObjectStoreError>> + Send;

    /// Describe an object without transferring its bytes.
    fn head(
        &self,
        key: &ObjectKey,
    ) -> impl Future<Output = Result<ObjectMetadata, ObjectStoreError>> + Send;

    /// Delete an object. Deleting an absent object succeeds (idempotent).
    fn delete(&self, key: &ObjectKey) -> impl Future<Output = Result<(), ObjectStoreError>> + Send;
}

/// An opaque, equality-comparable storage version token.
///
/// Tokens are produced only by [`ConditionalObjectStore::read_versioned`]. They
/// are bound to the adapter's storage namespace and the exact object key, and
/// they are not ordered, serializable, or constructible by callers. A token is
/// not a content digest and carries no claim that an ETag is a checksum.
#[derive(Clone, PartialEq, Eq)]
pub struct ObjectVersion(VersionKind);

#[derive(Clone, PartialEq, Eq)]
enum VersionKind {
    Fake {
        instance: VersionIdentity,
        key: ObjectKey,
        version: u64,
    },
    #[cfg(feature = "s3")]
    S3 {
        endpoint: String,
        region: String,
        bucket: String,
        key: String,
        etag: String,
    },
}

/// Identity of one fake-store instance. Cloning shares the marker; comparison
/// is pointer identity, not unit-value equality.
#[derive(Clone, Debug)]
pub(crate) struct VersionIdentity(Arc<()>);

impl VersionIdentity {
    pub(crate) fn new() -> Self {
        Self(Arc::new(()))
    }
}

impl PartialEq for VersionIdentity {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for VersionIdentity {}

impl ObjectVersion {
    pub(crate) fn fake(instance: &VersionIdentity, key: &ObjectKey, version: u64) -> Self {
        Self(VersionKind::Fake {
            instance: instance.clone(),
            key: key.clone(),
            version,
        })
    }

    pub(crate) fn fake_parts(&self) -> Option<(&VersionIdentity, &ObjectKey, u64)> {
        match &self.0 {
            VersionKind::Fake {
                instance,
                key,
                version,
            } => Some((instance, key, *version)),
            #[cfg(feature = "s3")]
            VersionKind::S3 { .. } => None,
        }
    }

    #[cfg(feature = "s3")]
    pub(crate) fn s3(endpoint: &str, region: &str, bucket: &str, key: &str, etag: &str) -> Self {
        Self(VersionKind::S3 {
            endpoint: endpoint.to_owned(),
            region: region.to_owned(),
            bucket: bucket.to_owned(),
            key: key.to_owned(),
            etag: etag.to_owned(),
        })
    }

    #[cfg(feature = "s3")]
    pub(crate) fn s3_etag<'a>(
        &'a self,
        endpoint: &str,
        region: &str,
        bucket: &str,
        key: &str,
    ) -> Option<&'a str> {
        match &self.0 {
            VersionKind::S3 {
                endpoint: token_endpoint,
                region: token_region,
                bucket: token_bucket,
                key: token_key,
                etag,
            } if token_endpoint == endpoint
                && token_region == region
                && token_bucket == bucket
                && token_key == key =>
            {
                Some(etag)
            }
            _ => None,
        }
    }
}

impl fmt::Debug for ObjectVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ObjectVersion(<redacted>)")
    }
}

/// A coherent versioned observation: bytes and the token observed with them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionedObject {
    /// Exact object bytes.
    pub bytes: Vec<u8>,
    /// Storage version associated with those bytes.
    pub version: ObjectVersion,
}

/// The outcome taxonomy of a conditional write.
#[derive(Debug)]
pub enum ConditionalWriteError {
    /// The condition definitively did not hold; nothing was applied.
    Conflict,
    /// The operation was definitively rejected before application.
    Rejected(ObjectStoreError),
    /// Possible application whose outcome cannot be confirmed.
    ///
    /// The adapter performs no reconciliation or retry. A caller that drops the
    /// future after possible submission must treat the outcome as unknown even
    /// though no error value is returned.
    OutcomeUnknown(ObjectStoreError),
}

impl fmt::Display for ConditionalWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict => f.write_str("conditional write conflict"),
            Self::Rejected(error) => write!(f, "conditional write rejected: {error}"),
            Self::OutcomeUnknown(error) => {
                write!(f, "conditional write outcome unknown: {error}")
            }
        }
    }
}

impl std::error::Error for ConditionalWriteError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Conflict => None,
            Self::Rejected(error) | Self::OutcomeUnknown(error) => Some(error),
        }
    }
}

/// Conditional-update operations for mutable objects with exact storage tokens.
///
/// This extension is separate from [`ObjectStore`]: the immutable API and its
/// digest-based [`PutPrecondition::IfMatch`] path are unchanged. Implementations
/// must advertise [`ObjectStoreCapabilities::conditional_versioned_update`] and
/// fail closed otherwise.
pub trait ConditionalObjectStore: ObjectStore {
    /// Read an object and the storage version from the same observation.
    fn read_versioned(
        &self,
        key: &ObjectKey,
        limits: &TransferLimits,
    ) -> impl Future<Output = Result<VersionedObject, ObjectStoreError>> + Send;

    /// Atomically create an object if and only if no object exists.
    ///
    /// Any existing object is [`ConditionalWriteError::Conflict`], including
    /// one with byte-identical content.
    fn create_if_absent(
        &self,
        key: &ObjectKey,
        content: &ContentDescriptor,
        body: &[u8],
        limits: &TransferLimits,
    ) -> impl Future<Output = Result<(), ConditionalWriteError>> + Send;

    /// Atomically replace an object only if its storage version is exactly
    /// `expected_version`. The token is never refreshed inside this operation.
    fn compare_and_swap(
        &self,
        key: &ObjectKey,
        expected_version: &ObjectVersion,
        content: &ContentDescriptor,
        body: &[u8],
        limits: &TransferLimits,
    ) -> impl Future<Output = Result<(), ConditionalWriteError>> + Send;
}

/// Shared ownership of a [`ConditionalObjectStore`] is itself one.
impl<S: ConditionalObjectStore + ?Sized> ConditionalObjectStore for Arc<S> {
    fn read_versioned(
        &self,
        key: &ObjectKey,
        limits: &TransferLimits,
    ) -> impl Future<Output = Result<VersionedObject, ObjectStoreError>> + Send {
        (**self).read_versioned(key, limits)
    }

    fn create_if_absent(
        &self,
        key: &ObjectKey,
        content: &ContentDescriptor,
        body: &[u8],
        limits: &TransferLimits,
    ) -> impl Future<Output = Result<(), ConditionalWriteError>> + Send {
        (**self).create_if_absent(key, content, body, limits)
    }

    fn compare_and_swap(
        &self,
        key: &ObjectKey,
        expected_version: &ObjectVersion,
        content: &ContentDescriptor,
        body: &[u8],
        limits: &TransferLimits,
    ) -> impl Future<Output = Result<(), ConditionalWriteError>> + Send {
        (**self).compare_and_swap(key, expected_version, content, body, limits)
    }
}

/// Shared ownership of any [`ObjectStore`] is itself an [`ObjectStore`].
///
/// This lets one adapter instance be shared by a cache fill path and by
/// orchestration code without cloning the underlying client.
impl<S: ObjectStore + ?Sized> ObjectStore for Arc<S> {
    fn capabilities(&self) -> ObjectStoreCapabilities {
        (**self).capabilities()
    }

    fn put(
        &self,
        key: &ObjectKey,
        expected: &ContentDescriptor,
        body: &[u8],
        precondition: PutPrecondition,
        limits: &TransferLimits,
    ) -> impl Future<Output = Result<PutOutcome, ObjectStoreError>> + Send {
        (**self).put(key, expected, body, precondition, limits)
    }

    fn get(
        &self,
        key: &ObjectKey,
        range: Option<ByteRange>,
        limits: &TransferLimits,
    ) -> impl Future<Output = Result<Vec<u8>, ObjectStoreError>> + Send {
        (**self).get(key, range, limits)
    }

    fn head(
        &self,
        key: &ObjectKey,
    ) -> impl Future<Output = Result<ObjectMetadata, ObjectStoreError>> + Send {
        (**self).head(key)
    }

    fn delete(&self, key: &ObjectKey) -> impl Future<Output = Result<(), ObjectStoreError>> + Send {
        (**self).delete(key)
    }
}
