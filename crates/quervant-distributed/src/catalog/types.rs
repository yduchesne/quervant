//! Validated D02 catalog domain types (D02 §4.1).
//!
//! Every identity is a private-field newtype with a validated constructor. No
//! type here allocates an index id, mutates a lifecycle, or grants authority:
//! all such transitions live in the transactional store. Identities are typed
//! separately so a cluster id, an index id and an operation id can never be
//! interchanged, and no `Default` is provided for identity or version types.

use std::fmt;

use quervant_core::contract::document::DocumentKey;

/// Fixed number of lowercase hex characters in a 16-byte identity.
const HEX_16_LEN: usize = 32;

/// Result alias for catalog operations.
pub type CatalogResult<T> = Result<T, CatalogError>;

/// The closed catalog failure set.
///
/// No variant carries a raw backend error, credential, endpoint or persisted
/// record. [`CatalogError::AmbiguousWrite`] retains only the validated
/// operation id the caller supplied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogError {
    /// A caller-supplied value is structurally invalid.
    InvalidInput,
    /// A bounded limit (count, bytes, version) was exceeded.
    LimitExceeded,
    /// A recognized persisted format version is not supported.
    UnsupportedFormat,
    /// A persisted schema is incompatible with the approved registry.
    IncompatibleSchema,
    /// Persisted bytes are malformed, non-canonical or internally inconsistent.
    CorruptMetadata,
    /// The observed cluster identity does not match the configured one.
    WrongCluster,
    /// No catalog namespace exists and it must be bootstrapped explicitly.
    NotInitialized,
    /// The catalog namespace is already initialized.
    AlreadyInitialized,
    /// A referenced index id was never allocated.
    NotFound,
    /// The requested index name is already bound.
    NameConflict,
    /// The caller's expected entry version is stale.
    StaleEntry,
    /// The requested transition is invalid for the current lifecycle.
    InvalidLifecycle,
    /// The requested transition is invalid for the current record state.
    InvalidTransition,
    /// A different command was already committed under this operation id.
    OperationConflict,
    /// A compare-and-swap precondition failed; no writes were applied.
    Conflict,
    /// The pinned catalog view has been compacted away.
    SnapshotExpired,
    /// The operation's absolute deadline elapsed.
    Deadline,
    /// The backend is unreachable or returned a transient failure.
    Unavailable,
    /// The backend denied the operation before any write was submitted.
    PermissionDenied,
    /// A mutation was submitted but its outcome is not confirmed.
    AmbiguousWrite(OperationId),
    /// A bootstrap was submitted but its outcome is not confirmed.
    BootstrapAmbiguous,
}

impl fmt::Display for CatalogError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::InvalidInput => "invalid input",
            Self::LimitExceeded => "limit exceeded",
            Self::UnsupportedFormat => "unsupported format",
            Self::IncompatibleSchema => "incompatible schema",
            Self::CorruptMetadata => "corrupt metadata",
            Self::WrongCluster => "wrong cluster",
            Self::NotInitialized => "not initialized",
            Self::AlreadyInitialized => "already initialized",
            Self::NotFound => "not found",
            Self::NameConflict => "name conflict",
            Self::StaleEntry => "stale entry version",
            Self::InvalidLifecycle => "invalid lifecycle",
            Self::InvalidTransition => "invalid transition",
            Self::OperationConflict => "operation conflict",
            Self::Conflict => "conflict",
            Self::SnapshotExpired => "snapshot expired",
            Self::Deadline => "deadline exceeded",
            Self::Unavailable => "unavailable",
            Self::PermissionDenied => "permission denied",
            Self::AmbiguousWrite(_) => "ambiguous write",
            Self::BootstrapAmbiguous => "bootstrap ambiguous",
        };
        formatter.write_str(text)
    }
}

impl std::error::Error for CatalogError {}

fn decode_hex16(text: &str) -> Option<[u8; 16]> {
    if text.len() != HEX_16_LEN || !text.is_ascii() {
        return None;
    }
    let bytes = text.as_bytes();
    let mut out = [0u8; 16];
    let (pairs, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    for (index, chunk) in pairs.iter().enumerate() {
        let high = (chunk[0] as char).to_digit(16)?;
        let low = (chunk[1] as char).to_digit(16)?;
        // Reject upper-case hex: only `0-9a-f` is canonical.
        if chunk[0].is_ascii_uppercase() || chunk[1].is_ascii_uppercase() {
            return None;
        }
        out[index] = ((high << 4) | low) as u8;
    }
    Some(out)
}

fn encode_hex16(bytes: &[u8; 16]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(HEX_16_LEN);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

/// Immutable logical cluster identity (never a physical etcd id).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClusterId([u8; 16]);

impl ClusterId {
    /// Construct from raw bytes, rejecting the all-zero identity.
    pub fn from_bytes(bytes: [u8; 16]) -> CatalogResult<Self> {
        if bytes.iter().all(|byte| *byte == 0) {
            return Err(CatalogError::InvalidInput);
        }
        Ok(Self(bytes))
    }

    /// Parse exactly 32 lowercase hex ASCII characters.
    pub fn parse(text: &str) -> CatalogResult<Self> {
        let bytes = decode_hex16(text).ok_or(CatalogError::InvalidInput)?;
        Self::from_bytes(bytes)
    }

    /// Raw big-endian bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

impl fmt::Display for ClusterId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&encode_hex16(&self.0))
    }
}

impl fmt::Debug for ClusterId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "ClusterId({self})")
    }
}

/// A monotonically allocated logical index id (never reused).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IndexId(u64);

impl IndexId {
    /// Build a reference id from a raw value, rejecting zero.
    pub fn new(value: u64) -> CatalogResult<Self> {
        if value == 0 {
            return Err(CatalogError::InvalidInput);
        }
        Ok(Self(value))
    }

    /// Parse exactly 16 lowercase hex characters (big-endian numeric order).
    pub fn parse(text: &str) -> CatalogResult<Self> {
        if text.len() != 16 || !text.is_ascii() {
            return Err(CatalogError::InvalidInput);
        }
        let mut value: u64 = 0;
        for ch in text.chars() {
            if ch.is_ascii_uppercase() {
                return Err(CatalogError::InvalidInput);
            }
            let digit = ch.to_digit(16).ok_or(CatalogError::InvalidInput)?;
            value = (value << 4) | u64::from(digit);
        }
        Self::new(value)
    }

    /// The raw numeric value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl fmt::Display for IndexId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:016x}", self.0)
    }
}

impl fmt::Debug for IndexId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "IndexId({self})")
    }
}

/// An opaque caller-generated idempotency/correlation identity.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OperationId([u8; 16]);

impl OperationId {
    /// Construct from raw bytes, rejecting the all-zero identity.
    pub fn from_bytes(bytes: [u8; 16]) -> CatalogResult<Self> {
        if bytes.iter().all(|byte| *byte == 0) {
            return Err(CatalogError::InvalidInput);
        }
        Ok(Self(bytes))
    }

    /// Parse exactly 32 lowercase hex ASCII characters.
    pub fn parse(text: &str) -> CatalogResult<Self> {
        let bytes = decode_hex16(text).ok_or(CatalogError::InvalidInput)?;
        Self::from_bytes(bytes)
    }

    /// Raw big-endian bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

impl fmt::Display for OperationId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&encode_hex16(&self.0))
    }
}

impl fmt::Debug for OperationId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "OperationId({self})")
    }
}

/// A validated, nonzero provisioning-operation identity.
///
/// This is a distinct type from [`OperationId`] even though it shares the same
/// 16-byte width: one provisioning operation is a D04-P1 initialization
/// identity, while a catalog operation id is a D02 idempotency identity. The
/// Begin receipt is keyed by the underlying catalog operation id, but callers
/// cannot accidentally pass an arbitrary catalog operation where a provisioning
/// operation is required (or the reverse).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProvisioningOperationId(OperationId);

impl ProvisioningOperationId {
    /// Wrap an already validated nonzero catalog operation id.
    #[must_use]
    pub const fn new(operation: OperationId) -> Self {
        Self(operation)
    }

    /// Construct from raw bytes, rejecting the all-zero identity.
    pub fn from_bytes(bytes: [u8; 16]) -> CatalogResult<Self> {
        Ok(Self(OperationId::from_bytes(bytes)?))
    }

    /// Parse exactly 32 lowercase hex ASCII characters.
    pub fn parse(text: &str) -> CatalogResult<Self> {
        Ok(Self(OperationId::parse(text)?))
    }

    /// The underlying catalog operation id used for the immutable Begin receipt.
    #[must_use]
    pub const fn operation_id(self) -> OperationId {
        self.0
    }

    /// Raw big-endian bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 16] {
        self.0.as_bytes()
    }
}

impl fmt::Display for ProvisioningOperationId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, formatter)
    }
}

impl fmt::Debug for ProvisioningOperationId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "ProvisioningOperationId({self})")
    }
}

/// The maximum admitted schema version.
pub const MAX_SCHEMA_VERSION: u64 = 1024;

/// A monotone per-index schema version in `1..=1024`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SchemaVersion(u64);

impl SchemaVersion {
    /// Initial schema version.
    pub const INITIAL: Self = Self(1);

    /// Validate a raw schema version.
    pub fn new(value: u64) -> CatalogResult<Self> {
        if value == 0 || value > MAX_SCHEMA_VERSION {
            return Err(CatalogError::InvalidInput);
        }
        Ok(Self(value))
    }

    /// The raw numeric value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    /// Checked successor, returning `LimitExceeded` at the operational cap.
    pub fn checked_next(self) -> CatalogResult<Self> {
        let next = self.0.checked_add(1).ok_or(CatalogError::LimitExceeded)?;
        if next > MAX_SCHEMA_VERSION {
            return Err(CatalogError::LimitExceeded);
        }
        Ok(Self(next))
    }
}

impl fmt::Display for SchemaVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

impl fmt::Debug for SchemaVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "SchemaVersion({})", self.0)
    }
}

/// The catalog version of an index's last successful entry mutation.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntryVersion(u64);

impl EntryVersion {
    /// Validate a nonzero entry version.
    pub fn new(value: u64) -> CatalogResult<Self> {
        if value == 0 {
            return Err(CatalogError::InvalidInput);
        }
        Ok(Self(value))
    }

    /// The raw numeric value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl fmt::Display for EntryVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

impl fmt::Debug for EntryVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "EntryVersion({})", self.0)
    }
}

/// The logical catalog sequence number (independent of etcd MVCC revisions).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CatalogVersion(u64);

impl CatalogVersion {
    /// Validate a raw catalog version (zero only for fresh meta).
    #[must_use]
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// The raw numeric value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    /// Checked successor, bounded so `version + 1` fits a positive `i64`.
    pub fn checked_next(self) -> CatalogResult<Self> {
        let next = self.0.checked_add(1).ok_or(CatalogError::LimitExceeded)?;
        // Meta KV version must equal `catalog_version + 1` when representable.
        if next > (i64::MAX as u64) - 1 {
            return Err(CatalogError::LimitExceeded);
        }
        Ok(Self(next))
    }
}

impl fmt::Display for CatalogVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

impl fmt::Debug for CatalogVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "CatalogVersion({})", self.0)
    }
}

/// Maximum index-name length in bytes.
pub const MAX_INDEX_NAME_BYTES: usize = 63;

/// A unique, exact, lower-case logical index name.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IndexName(String);

impl IndexName {
    /// Validate and own an index name.
    ///
    /// The name is `1..=63` ASCII bytes, begins with `[a-z0-9]` and continues
    /// with `[a-z0-9_-]`. There is no folding, trimming or Unicode.
    pub fn new(name: impl Into<String>) -> CatalogResult<Self> {
        let name = name.into();
        let bytes = name.as_bytes();
        if bytes.is_empty() || bytes.len() > MAX_INDEX_NAME_BYTES {
            return Err(CatalogError::InvalidInput);
        }
        let first = bytes[0];
        if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
            return Err(CatalogError::InvalidInput);
        }
        for byte in bytes {
            if !(byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || *byte == b'_'
                || *byte == b'-')
            {
                return Err(CatalogError::InvalidInput);
            }
        }
        Ok(Self(name))
    }

    /// The exact name bytes.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for IndexName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl fmt::Debug for IndexName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "IndexName({:?})", self.0)
    }
}

/// The maximum admitted shard count.
pub const MAX_SHARD_COUNT: u32 = 1024;

/// Stable routing hash tag for SHA-256 / first-8-bytes / big-endian modulo.
pub const ROUTING_HASH_TAG: u16 = 1;
/// Stable routing version.
pub const ROUTING_VERSION: u64 = 1;

/// The immutable, versioned fixed-shard routing topology.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RoutingTopology {
    shard_count: u32,
}

impl RoutingTopology {
    /// Validate a fixed shard count in `1..=1024`.
    pub fn new(shard_count: u32) -> CatalogResult<Self> {
        if shard_count == 0 || shard_count > MAX_SHARD_COUNT {
            return Err(CatalogError::InvalidInput);
        }
        Ok(Self { shard_count })
    }

    /// Validate a persisted topology, refusing any other hash or version.
    pub fn decode(shard_count: u32, hash_tag: u16, routing_version: u64) -> CatalogResult<Self> {
        if hash_tag != ROUTING_HASH_TAG || routing_version != ROUTING_VERSION {
            return Err(CatalogError::UnsupportedFormat);
        }
        // This constructor interprets a PERSISTED count, so an out-of-range
        // value is corruption (caller-supplied `new` still returns InvalidInput).
        Self::new(shard_count).map_err(|_| CatalogError::CorruptMetadata)
    }

    /// The configured shard count.
    #[must_use]
    pub const fn shard_count(self) -> u32 {
        self.shard_count
    }

    /// The persisted hash tag.
    #[must_use]
    pub const fn hash_tag(self) -> u16 {
        ROUTING_HASH_TAG
    }

    /// The persisted routing version.
    #[must_use]
    pub const fn routing_version(self) -> u64 {
        ROUTING_VERSION
    }

    /// Enumerate shard numbers `0..count` in ascending order.
    pub fn shards(self) -> impl Iterator<Item = u32> {
        0..self.shard_count
    }

    /// Build a qualified logical shard id, validating the shard number.
    pub fn shard(
        self,
        cluster: ClusterId,
        index: IndexId,
        shard: u32,
    ) -> CatalogResult<LogicalShardId> {
        if shard >= self.shard_count {
            return Err(CatalogError::InvalidInput);
        }
        Ok(LogicalShardId {
            cluster,
            index,
            shard,
        })
    }

    /// Route a document key to its shard.
    ///
    /// `SHA-256(key.as_str().as_bytes())`, first eight digest bytes as an
    /// unsigned big-endian `u64`, modulo the fixed shard count. No
    /// normalization, case folding, analyzer use, placement or revision input.
    #[must_use]
    pub fn route(self, cluster: ClusterId, index: IndexId, key: &DocumentKey) -> LogicalShardId {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(key.as_str().as_bytes());
        let mut first = [0u8; 8];
        first.copy_from_slice(&digest[..8]);
        let value = u64::from_be_bytes(first);
        let shard = u32::try_from(value % u64::from(self.shard_count))
            .expect("shard count is validated to fit u32");
        LogicalShardId {
            cluster,
            index,
            shard,
        }
    }
}

/// A qualified logical shard identity: cluster + index + shard number.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct LogicalShardId {
    cluster: ClusterId,
    index: IndexId,
    shard: u32,
}

impl LogicalShardId {
    /// The owning logical cluster.
    #[must_use]
    pub const fn cluster(self) -> ClusterId {
        self.cluster
    }

    /// The owning logical index.
    #[must_use]
    pub const fn index(self) -> IndexId {
        self.index
    }

    /// The zero-based shard number.
    #[must_use]
    pub const fn shard(self) -> u32 {
        self.shard
    }
}

/// The explicit, metadata-only index lifecycle.
///
/// The authorized order is `Creating -> Provisioning -> Provisioned -> Active`;
/// the metadata-only `Creating -> DeletingUnprovisioned -> Deleted` tombstone
/// path is retained. `Provisioning`, `Provisioned` and `Active` never return to
/// `Creating`. `Active` records are decoded for format-1 compatibility only:
/// no production catalog, control or service path produces or transitions to
/// `Active`, and no variant asserts readiness or publication.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum IndexLifecycle {
    /// Name and schema may still change; never provisioned.
    Creating,
    /// Unprovisioned tombstone in progress; the name stays reserved.
    DeletingUnprovisioned,
    /// Terminal metadata tombstone.
    Deleted,
    /// Initialization in progress: schema/routing are frozen and confirmed
    /// shard authority is durably recorded. Not ready.
    Provisioning,
    /// Initialization completed: every shard has a confirmed initial authority
    /// and both explicit domain records. Not ready and not activated.
    Provisioned,
    /// Format-1 compatibility state for an activated index. Decoded only;
    /// production code never constructs or transitions to it.
    Active,
}

impl IndexLifecycle {
    /// Stable persisted tag.
    #[must_use]
    pub const fn tag(self) -> u8 {
        match self {
            Self::Creating => 1,
            Self::DeletingUnprovisioned => 2,
            Self::Deleted => 3,
            Self::Provisioning => 4,
            Self::Provisioned => 5,
            Self::Active => 6,
        }
    }

    /// Map a persisted tag, refusing unknown values.
    pub fn from_tag(tag: u8) -> CatalogResult<Self> {
        match tag {
            1 => Ok(Self::Creating),
            2 => Ok(Self::DeletingUnprovisioned),
            3 => Ok(Self::Deleted),
            4 => Ok(Self::Provisioning),
            5 => Ok(Self::Provisioned),
            6 => Ok(Self::Active),
            _ => Err(CatalogError::CorruptMetadata),
        }
    }

    /// Whether this lifecycle still admits desired placement when the frozen
    /// schema and routing match. `Creating`, `Provisioning`, `Provisioned` and
    /// `Active` are placement-valid; the tombstone states remove placement.
    #[must_use]
    pub const fn admits_placement(self) -> bool {
        matches!(
            self,
            Self::Creating | Self::Provisioning | Self::Provisioned | Self::Active
        )
    }

    /// Whether the exact name/schema may still be replaced. Only `Creating`.
    #[must_use]
    pub const fn admits_schema_replacement(self) -> bool {
        matches!(self, Self::Creating)
    }

    /// Whether the metadata-only unprovisioned tombstone may begin.
    #[must_use]
    pub const fn admits_unprovisioned_delete(self) -> bool {
        matches!(self, Self::Creating)
    }
}

impl fmt::Display for IndexLifecycle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Creating => "Creating",
            Self::DeletingUnprovisioned => "DeletingUnprovisioned",
            Self::Deleted => "Deleted",
            Self::Provisioning => "Provisioning",
            Self::Provisioned => "Provisioned",
            Self::Active => "Active",
        })
    }
}

/// An immutable, admitted catalog view bound to one exact MVCC revision.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CatalogView {
    cluster_id: ClusterId,
    native_id: u64,
    revision: i64,
    catalog_version: CatalogVersion,
}

impl CatalogView {
    /// Validate and admit a view from trusted observed catalog metadata.
    ///
    /// Crate-private: a view is only ever produced by a successful validated
    /// catalog read. There is no public raw constructor or deserializer, so a
    /// caller cannot fabricate a pinned revision or catalog version.
    pub(crate) fn new(
        cluster_id: ClusterId,
        native_id: u64,
        revision: i64,
        catalog_version: CatalogVersion,
    ) -> CatalogResult<Self> {
        if revision <= 0 || native_id == 0 {
            return Err(CatalogError::CorruptMetadata);
        }
        Ok(Self {
            cluster_id,
            native_id,
            revision,
            catalog_version,
        })
    }

    /// The logical cluster identity.
    #[must_use]
    pub const fn cluster_id(self) -> ClusterId {
        self.cluster_id
    }

    /// The physical etcd cluster id observed at admission.
    #[must_use]
    pub const fn native_id(self) -> u64 {
        self.native_id
    }

    /// The positive etcd MVCC revision every dependent read pins.
    #[must_use]
    pub const fn revision(self) -> i64 {
        self.revision
    }

    /// The logical catalog version at admission.
    #[must_use]
    pub const fn catalog_version(self) -> CatalogVersion {
        self.catalog_version
    }
}

/// The immutable public metadata of one catalog index.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct IndexMetadata {
    pub(crate) cluster_id: ClusterId,
    pub(crate) index_id: IndexId,
    pub(crate) name: IndexName,
    pub(crate) lifecycle: IndexLifecycle,
    pub(crate) entry_version: EntryVersion,
    pub(crate) schema_version: SchemaVersion,
    pub(crate) schema_sha: [u8; 32],
    pub(crate) routing: RoutingTopology,
}

impl IndexMetadata {
    /// The owning logical cluster.
    #[must_use]
    pub const fn cluster_id(&self) -> ClusterId {
        self.cluster_id
    }

    /// The allocated logical index id.
    #[must_use]
    pub const fn index_id(&self) -> IndexId {
        self.index_id
    }

    /// The exact current name.
    #[must_use]
    pub const fn name(&self) -> &IndexName {
        &self.name
    }

    /// The metadata-only lifecycle.
    #[must_use]
    pub const fn lifecycle(&self) -> IndexLifecycle {
        self.lifecycle
    }

    /// The optimistic entry version.
    #[must_use]
    pub const fn entry_version(&self) -> EntryVersion {
        self.entry_version
    }

    /// The current schema version.
    #[must_use]
    pub const fn schema_version(&self) -> SchemaVersion {
        self.schema_version
    }

    /// The current canonical schema fingerprint.
    #[must_use]
    pub const fn schema_sha(&self) -> &[u8; 32] {
        &self.schema_sha
    }

    /// The fixed routing topology.
    #[must_use]
    pub const fn routing(&self) -> RoutingTopology {
        self.routing
    }
}

/// A fully validated catalog entry: metadata plus its current descriptor.
pub struct CatalogEntry {
    pub(crate) metadata: IndexMetadata,
    pub(crate) schema: crate::catalog::schema::SchemaDescriptor,
}

impl CatalogEntry {
    /// The index metadata.
    #[must_use]
    pub const fn metadata(&self) -> &IndexMetadata {
        &self.metadata
    }

    /// The current canonical schema descriptor.
    #[must_use]
    pub const fn schema(&self) -> &crate::catalog::schema::SchemaDescriptor {
        &self.schema
    }
}

impl fmt::Debug for CatalogEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CatalogEntry")
            .field("metadata", &self.metadata)
            .finish_non_exhaustive()
    }
}

/// A bounded, ascending page of catalog entries at one exact view.
pub struct CatalogPage {
    view: CatalogView,
    entries: Vec<CatalogEntry>,
    next_after: Option<IndexId>,
}

impl CatalogPage {
    pub(crate) fn new(
        view: CatalogView,
        entries: Vec<CatalogEntry>,
        next_after: Option<IndexId>,
    ) -> Self {
        Self {
            view,
            entries,
            next_after,
        }
    }

    /// The page's bound view.
    #[must_use]
    pub const fn view(&self) -> CatalogView {
        self.view
    }

    /// The validated entries, ascending by [`IndexId`].
    #[must_use]
    pub fn entries(&self) -> &[CatalogEntry] {
        &self.entries
    }

    /// The cursor for the next page, if any.
    #[must_use]
    pub const fn next_after(&self) -> Option<IndexId> {
        self.next_after
    }
}

impl fmt::Debug for CatalogPage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CatalogPage")
            .field("view", &self.view)
            .field("entries", &self.entries.len())
            .field("next_after", &self.next_after)
            .finish()
    }
}

/// The immutable historical receipt of one committed metadata command.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct MutationReceipt {
    pub(crate) cluster_id: ClusterId,
    pub(crate) operation_id: OperationId,
    pub(crate) command_kind: u8,
    pub(crate) command_sha: [u8; 32],
    pub(crate) catalog_version: CatalogVersion,
    pub(crate) index_id: IndexId,
    pub(crate) resulting_name: IndexName,
    pub(crate) resulting_lifecycle: IndexLifecycle,
    pub(crate) resulting_schema_version: SchemaVersion,
    pub(crate) resulting_schema_sha: [u8; 32],
}

impl MutationReceipt {
    /// The owning logical cluster.
    #[must_use]
    pub const fn cluster_id(&self) -> ClusterId {
        self.cluster_id
    }

    /// The operation id this receipt was committed under.
    #[must_use]
    pub const fn operation_id(&self) -> OperationId {
        self.operation_id
    }

    /// The stable command tag.
    #[must_use]
    pub const fn command_kind(&self) -> u8 {
        self.command_kind
    }

    /// The canonical command digest.
    #[must_use]
    pub const fn command_sha(&self) -> &[u8; 32] {
        &self.command_sha
    }

    /// The catalog version produced by this command.
    #[must_use]
    pub const fn catalog_version(&self) -> CatalogVersion {
        self.catalog_version
    }

    /// The entry version, equal to [`Self::catalog_version`].
    #[must_use]
    pub fn entry_version(&self) -> EntryVersion {
        EntryVersion(self.catalog_version.get())
    }

    /// The affected index id.
    #[must_use]
    pub const fn index_id(&self) -> IndexId {
        self.index_id
    }

    /// The historical resulting name (never re-resolved against current state).
    #[must_use]
    pub const fn resulting_name(&self) -> &IndexName {
        &self.resulting_name
    }

    /// The historical resulting lifecycle.
    #[must_use]
    pub const fn resulting_lifecycle(&self) -> IndexLifecycle {
        self.resulting_lifecycle
    }

    /// The historical resulting schema version.
    #[must_use]
    pub const fn resulting_schema_version(&self) -> SchemaVersion {
        self.resulting_schema_version
    }

    /// The historical resulting schema fingerprint.
    #[must_use]
    pub const fn resulting_schema_sha(&self) -> &[u8; 32] {
        &self.resulting_schema_sha
    }
}

/// Stable command tags shared by the digest and the receipt.
pub(crate) mod command_tag {
    pub(crate) const CREATE: u8 = 1;
    pub(crate) const RENAME: u8 = 2;
    pub(crate) const REPLACE_SCHEMA: u8 = 3;
    pub(crate) const BEGIN_DELETE_UNPROVISIONED: u8 = 4;
    pub(crate) const FINISH_DELETE_UNPROVISIONED: u8 = 5;
    pub(crate) const BEGIN_PROVISIONING: u8 = 6;
    pub(crate) const FINISH_PROVISIONING: u8 = 7;
    /// Reserved format-1 command tag for a future activation transaction.
    pub(crate) const ACTIVATE: u8 = 8;
}
