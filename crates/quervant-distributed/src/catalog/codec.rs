//! Versioned catalog record envelope and body codec (D02 §5.2).
//!
//! This is a private catalog format, deliberately separate from the core
//! segment format and from the D01 RPC protobuf. All catalog multibyte integers
//! are big-endian. The core schema descriptor carried inside a schema record is
//! opaque, canonical, little-endian core bytes; it is never reinterpreted here.
//!
//! The envelope is:
//!
//! ```text
//! magic            [u8;4] = b"QCAT"
//! format_version   u16 BE = 1
//! record_kind      u8
//! reserved         u8     = 0
//! body_len         u32 BE
//! body             exactly body_len bytes
//! checksum         [u8;32] = SHA256(b"quervant-catalog-record-v1\0" || magic..body)
//! ```

use sha2::{Digest, Sha256};

use super::types::{
    CatalogError, CatalogResult, CatalogVersion, ClusterId, EntryVersion, IndexId, IndexLifecycle,
    IndexName, LogicalShardId, OperationId, ProvisioningOperationId, RoutingTopology,
    SchemaVersion,
};

pub(crate) const MAGIC: [u8; 4] = *b"QCAT";
pub(crate) const FORMAT_VERSION: u16 = 1;
const CHECKSUM_DOMAIN: &[u8] = b"quervant-catalog-record-v1\0";
/// Fixed envelope overhead: magic(4) + version(2) + kind(1) + reserved(1) + len(4) + checksum(32).
pub(crate) const RECORD_OVERHEAD: usize = 12 + 32;
pub(crate) const MAX_RECORD_BYTES: usize = 65_536;
pub(crate) const MAX_BODY_BYTES: usize = MAX_RECORD_BYTES - RECORD_OVERHEAD;

pub(crate) const KIND_META: u8 = 1;
pub(crate) const KIND_INDEX: u8 = 2;
pub(crate) const KIND_NAME: u8 = 3;
pub(crate) const KIND_SCHEMA: u8 = 4;
pub(crate) const KIND_RECEIPT: u8 = 5;
pub(crate) const KIND_PROVISIONING: u8 = 6;
pub(crate) const KIND_GRANT: u8 = 7;
pub(crate) const KIND_RECOVERY: u8 = 8;

/// The initial recovery generation and both metadata domains' initial value.
pub(crate) const INITIAL_RECOVERY_GENERATION: u64 = 1;
/// The `NORMAL` recovery gate phase.
pub(crate) const PHASE_NORMAL: u8 = 1;
/// The `FENCING` recovery gate phase (ordinary admission closed).
pub(crate) const PHASE_FENCING: u8 = 2;
/// The `RECONCILING` recovery gate phase (barrier confirmed, reset next).
pub(crate) const PHASE_RECONCILING: u8 = 3;
/// The `FINISHING` recovery gate phase (reset confirmed, finish next).
pub(crate) const PHASE_FINISHING: u8 = 4;
/// The initial recovery-control operation-presence flag (no recovery running).
pub(crate) const OPERATION_ABSENT: u8 = 0;
/// The operational recovery-control operation-presence flag.
pub(crate) const OPERATION_PRESENT: u8 = 1;
/// The initial grant-allocation presence flags (no epoch, no grant).
pub(crate) const ALLOCATION_EMPTY: u8 = 0;
/// The populated grant-allocation presence flags (epoch and latest grant).
pub(crate) const ALLOCATION_POPULATED: u8 = 3;
/// Maximum provisioned shards (matching the catalog routing cap).
pub(crate) const MAX_PROVISIONING_SHARDS: u32 = 1024;

// ---------------------------------------------------------------------------
// Bounded writer / reader.
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Writer {
    out: Vec<u8>,
}

impl Writer {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            out: Vec::with_capacity(capacity),
        }
    }

    fn u8(&mut self, value: u8) {
        self.out.push(value);
    }

    fn u16(&mut self, value: u16) {
        self.out.extend_from_slice(&value.to_be_bytes());
    }

    fn u32(&mut self, value: u32) {
        self.out.extend_from_slice(&value.to_be_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.out.extend_from_slice(&value.to_be_bytes());
    }

    fn raw(&mut self, bytes: &[u8]) {
        self.out.extend_from_slice(bytes);
    }

    /// Length-prefixed (`u8`) validated index name.
    fn name(&mut self, name: &IndexName) -> CatalogResult<()> {
        let bytes = name.as_str().as_bytes();
        let len = u8::try_from(bytes.len()).map_err(|_| CatalogError::LimitExceeded)?;
        self.u8(len);
        self.raw(bytes);
        Ok(())
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len() - self.offset
    }

    fn take(&mut self, len: usize) -> CatalogResult<&'a [u8]> {
        if len > self.remaining() {
            return Err(CatalogError::CorruptMetadata);
        }
        let start = self.offset;
        self.offset += len;
        Ok(&self.bytes[start..self.offset])
    }

    fn u8(&mut self) -> CatalogResult<u8> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> CatalogResult<u16> {
        let bytes = self.take(2)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn u32(&mut self) -> CatalogResult<u32> {
        let bytes = self.take(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn u64(&mut self) -> CatalogResult<u64> {
        let bytes = self.take(8)?;
        let mut array = [0u8; 8];
        array.copy_from_slice(bytes);
        Ok(u64::from_be_bytes(array))
    }

    fn array16(&mut self) -> CatalogResult<[u8; 16]> {
        let bytes = self.take(16)?;
        let mut array = [0u8; 16];
        array.copy_from_slice(bytes);
        Ok(array)
    }

    fn array32(&mut self) -> CatalogResult<[u8; 32]> {
        let bytes = self.take(32)?;
        let mut array = [0u8; 32];
        array.copy_from_slice(bytes);
        Ok(array)
    }

    fn cid(&mut self) -> CatalogResult<ClusterId> {
        let bytes = self.take(16)?;
        let mut array = [0u8; 16];
        array.copy_from_slice(bytes);
        // A persisted zero identity is corrupt metadata, not caller input.
        ClusterId::from_bytes(array).map_err(|_| CatalogError::CorruptMetadata)
    }

    fn op(&mut self) -> CatalogResult<OperationId> {
        let bytes = self.take(16)?;
        let mut array = [0u8; 16];
        array.copy_from_slice(bytes);
        OperationId::from_bytes(array).map_err(|_| CatalogError::CorruptMetadata)
    }

    fn name(&mut self) -> CatalogResult<IndexName> {
        let len = usize::from(self.u8()?);
        let bytes = self.take(len)?;
        let text = std::str::from_utf8(bytes).map_err(|_| CatalogError::CorruptMetadata)?;
        IndexName::new(text).map_err(|_| CatalogError::CorruptMetadata)
    }

    fn expect_end(&self) -> CatalogResult<()> {
        if self.offset == self.bytes.len() {
            Ok(())
        } else {
            Err(CatalogError::CorruptMetadata)
        }
    }

    fn index_id(&mut self) -> CatalogResult<IndexId> {
        IndexId::new(self.u64()?).map_err(|_| CatalogError::CorruptMetadata)
    }

    fn schema_version(&mut self) -> CatalogResult<SchemaVersion> {
        SchemaVersion::new(self.u64()?).map_err(|_| CatalogError::CorruptMetadata)
    }
}

// ---------------------------------------------------------------------------
// Envelope.
// ---------------------------------------------------------------------------

fn checksum(frame: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(CHECKSUM_DOMAIN);
    hasher.update(frame);
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn wrap(kind: u8, body: &[u8]) -> CatalogResult<Vec<u8>> {
    if body.len() > MAX_BODY_BYTES {
        return Err(CatalogError::LimitExceeded);
    }
    let body_len = u32::try_from(body.len()).map_err(|_| CatalogError::LimitExceeded)?;
    let mut writer = Writer::with_capacity(RECORD_OVERHEAD + body.len());
    writer.raw(&MAGIC);
    writer.u16(FORMAT_VERSION);
    writer.u8(kind);
    writer.u8(0); // reserved
    writer.u32(body_len);
    writer.raw(body);
    let sum = checksum(&writer.out);
    writer.raw(&sum);
    Ok(writer.out)
}

/// Verify the envelope and return the body slice for `expected_kind`.
fn unwrap_record(bytes: &[u8], expected_kind: u8) -> CatalogResult<&[u8]> {
    if bytes.len() > MAX_RECORD_BYTES || bytes.len() < RECORD_OVERHEAD {
        return Err(CatalogError::CorruptMetadata);
    }
    let mut reader = Reader::new(bytes);
    if reader.take(4)? != MAGIC {
        return Err(CatalogError::CorruptMetadata);
    }
    let version = reader.u16()?;
    if version != FORMAT_VERSION {
        return Err(CatalogError::UnsupportedFormat);
    }
    let kind = reader.u8()?;
    let reserved = reader.u8()?;
    if reserved != 0 {
        return Err(CatalogError::CorruptMetadata);
    }
    if kind != expected_kind {
        return Err(CatalogError::CorruptMetadata);
    }
    let body_len = usize::try_from(reader.u32()?).map_err(|_| CatalogError::CorruptMetadata)?;
    if body_len > MAX_BODY_BYTES || reader.remaining() != body_len + 32 {
        return Err(CatalogError::CorruptMetadata);
    }
    let frame_len = 12 + body_len;
    let expected = checksum(&bytes[..frame_len]);
    let actual = &bytes[frame_len..];
    if actual != expected {
        return Err(CatalogError::CorruptMetadata);
    }
    let body = reader.take(body_len)?;
    reader.take(32)?;
    reader.expect_end()?;
    Ok(body)
}

fn require_canonical(encoded: &[u8], original: &[u8]) -> CatalogResult<()> {
    if encoded == original {
        Ok(())
    } else {
        Err(CatalogError::CorruptMetadata)
    }
}

// ---------------------------------------------------------------------------
// Kind 1 — Meta.
// ---------------------------------------------------------------------------

/// The single cluster binding and allocator/catalog sequence record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MetaRecord {
    pub(crate) cluster_id: ClusterId,
    pub(crate) native_etcd_id: u64,
    pub(crate) next_index: u64,
    pub(crate) catalog_version: CatalogVersion,
}

impl MetaRecord {
    pub(crate) fn encode(&self) -> CatalogResult<Vec<u8>> {
        if self.native_etcd_id == 0 || self.next_index == 0 {
            return Err(CatalogError::CorruptMetadata);
        }
        let mut body = Writer::with_capacity(40);
        body.raw(self.cluster_id.as_bytes());
        body.u64(self.native_etcd_id);
        body.u64(self.next_index);
        body.u64(self.catalog_version.get());
        wrap(KIND_META, &body.out)
    }

    pub(crate) fn decode(bytes: &[u8]) -> CatalogResult<Self> {
        let body = unwrap_record(bytes, KIND_META)?;
        let mut reader = Reader::new(body);
        let cluster_id = reader.cid()?;
        let native_etcd_id = reader.u64()?;
        let next_index = reader.u64()?;
        let catalog_version = CatalogVersion::new(reader.u64()?);
        reader.expect_end()?;
        if native_etcd_id == 0 || next_index == 0 {
            return Err(CatalogError::CorruptMetadata);
        }
        let record = Self {
            cluster_id,
            native_etcd_id,
            next_index,
            catalog_version,
        };
        require_canonical(&record.encode()?, bytes)?;
        Ok(record)
    }
}

// ---------------------------------------------------------------------------
// Kind 2 — Index.
// ---------------------------------------------------------------------------

/// One index record: lifecycle, current name/schema reference and routing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IndexRecord {
    pub(crate) cluster_id: ClusterId,
    pub(crate) index_id: IndexId,
    pub(crate) name: IndexName,
    pub(crate) lifecycle: IndexLifecycle,
    pub(crate) entry_version: EntryVersion,
    pub(crate) schema_version: SchemaVersion,
    pub(crate) schema_sha: [u8; 32],
    pub(crate) routing: RoutingTopology,
}

impl IndexRecord {
    pub(crate) fn encode(&self) -> CatalogResult<Vec<u8>> {
        let mut body = Writer::with_capacity(96);
        body.raw(self.cluster_id.as_bytes());
        body.u64(self.index_id.get());
        body.name(&self.name)?;
        body.u8(self.lifecycle.tag());
        body.u64(self.entry_version.get());
        body.u64(self.schema_version.get());
        body.raw(&self.schema_sha);
        body.u32(self.routing.shard_count());
        body.u16(self.routing.hash_tag());
        body.u64(self.routing.routing_version());
        wrap(KIND_INDEX, &body.out)
    }

    pub(crate) fn decode(bytes: &[u8]) -> CatalogResult<Self> {
        let body = unwrap_record(bytes, KIND_INDEX)?;
        let mut reader = Reader::new(body);
        let cluster_id = reader.cid()?;
        let index_id = reader.index_id()?;
        let name = reader.name()?;
        let lifecycle = IndexLifecycle::from_tag(reader.u8()?)?;
        let entry_version =
            EntryVersion::new(reader.u64()?).map_err(|_| CatalogError::CorruptMetadata)?;
        let schema_version = reader.schema_version()?;
        let schema_sha = reader.array32()?;
        let shard_count = reader.u32()?;
        let hash_tag = reader.u16()?;
        let routing_version = reader.u64()?;
        reader.expect_end()?;
        let routing = RoutingTopology::decode(shard_count, hash_tag, routing_version)?;
        let record = Self {
            cluster_id,
            index_id,
            name,
            lifecycle,
            entry_version,
            schema_version,
            schema_sha,
            routing,
        };
        require_canonical(&record.encode()?, bytes)?;
        Ok(record)
    }
}

// ---------------------------------------------------------------------------
// Kind 3 — Name binding.
// ---------------------------------------------------------------------------

/// A unique name -> index id binding record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NameRecord {
    pub(crate) cluster_id: ClusterId,
    pub(crate) name: IndexName,
    pub(crate) index_id: IndexId,
}

impl NameRecord {
    pub(crate) fn encode(&self) -> CatalogResult<Vec<u8>> {
        let mut body = Writer::with_capacity(32);
        body.raw(self.cluster_id.as_bytes());
        body.name(&self.name)?;
        body.u64(self.index_id.get());
        wrap(KIND_NAME, &body.out)
    }

    pub(crate) fn decode(bytes: &[u8]) -> CatalogResult<Self> {
        let body = unwrap_record(bytes, KIND_NAME)?;
        let mut reader = Reader::new(body);
        let cluster_id = reader.cid()?;
        let name = reader.name()?;
        let index_id = reader.index_id()?;
        reader.expect_end()?;
        let record = Self {
            cluster_id,
            name,
            index_id,
        };
        require_canonical(&record.encode()?, bytes)?;
        Ok(record)
    }
}

// ---------------------------------------------------------------------------
// Kind 4 — Schema descriptor.
// ---------------------------------------------------------------------------

/// An immutable canonical schema-descriptor record for one index version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SchemaRecord {
    pub(crate) cluster_id: ClusterId,
    pub(crate) index_id: IndexId,
    pub(crate) schema_version: SchemaVersion,
    pub(crate) descriptor: Vec<u8>,
    pub(crate) schema_sha: [u8; 32],
}

impl SchemaRecord {
    pub(crate) fn encode(&self) -> CatalogResult<Vec<u8>> {
        if self.descriptor.is_empty()
            || self.descriptor.len() > super::schema::MAX_DESCRIPTOR_BYTES
            || sha256(&self.descriptor) != self.schema_sha
        {
            return Err(CatalogError::CorruptMetadata);
        }
        let descriptor_len =
            u32::try_from(self.descriptor.len()).map_err(|_| CatalogError::LimitExceeded)?;
        let mut body = Writer::with_capacity(36 + self.descriptor.len());
        body.raw(self.cluster_id.as_bytes());
        body.u64(self.index_id.get());
        body.u64(self.schema_version.get());
        body.u32(descriptor_len);
        body.raw(&self.descriptor);
        body.raw(&self.schema_sha);
        wrap(KIND_SCHEMA, &body.out)
    }

    pub(crate) fn decode(bytes: &[u8]) -> CatalogResult<Self> {
        let body = unwrap_record(bytes, KIND_SCHEMA)?;
        let mut reader = Reader::new(body);
        let cluster_id = reader.cid()?;
        let index_id = reader.index_id()?;
        let schema_version = reader.schema_version()?;
        let descriptor_len =
            usize::try_from(reader.u32()?).map_err(|_| CatalogError::CorruptMetadata)?;
        if descriptor_len == 0 || descriptor_len > super::schema::MAX_DESCRIPTOR_BYTES {
            return Err(CatalogError::CorruptMetadata);
        }
        let remainder = descriptor_len
            .checked_add(32)
            .ok_or(CatalogError::CorruptMetadata)?;
        if reader.remaining() != remainder {
            return Err(CatalogError::CorruptMetadata);
        }
        let descriptor = reader.take(descriptor_len)?;
        let schema_sha = reader.array32()?;
        reader.expect_end()?;
        // Verify the embedded fingerprint on the borrowed slice BEFORE copying.
        if sha256(descriptor) != schema_sha {
            return Err(CatalogError::CorruptMetadata);
        }
        let descriptor = descriptor.to_vec();
        let record = Self {
            cluster_id,
            index_id,
            schema_version,
            descriptor,
            schema_sha,
        };
        require_canonical(&record.encode()?, bytes)?;
        Ok(record)
    }
}

// ---------------------------------------------------------------------------
// Kind 5 — Operation receipt.
// ---------------------------------------------------------------------------

/// An immutable historical receipt of one committed metadata command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReceiptRecord {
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

fn receipt_pair_valid(command_kind: u8, lifecycle: IndexLifecycle) -> bool {
    use super::types::command_tag;
    match command_kind {
        // Rename is allowed in every placement-valid lifecycle (Creating,
        // Provisioning, Provisioned, Active) and changes only the name/entry
        // version.
        command_tag::RENAME => lifecycle.admits_placement(),
        command_tag::CREATE | command_tag::REPLACE_SCHEMA => lifecycle == IndexLifecycle::Creating,
        command_tag::BEGIN_DELETE_UNPROVISIONED => {
            lifecycle == IndexLifecycle::DeletingUnprovisioned
        }
        command_tag::FINISH_DELETE_UNPROVISIONED => lifecycle == IndexLifecycle::Deleted,
        command_tag::BEGIN_PROVISIONING => lifecycle == IndexLifecycle::Provisioning,
        command_tag::FINISH_PROVISIONING => lifecycle == IndexLifecycle::Provisioned,
        command_tag::ACTIVATE => lifecycle == IndexLifecycle::Active,
        _ => false,
    }
}

impl ReceiptRecord {
    pub(crate) fn encode(&self) -> CatalogResult<Vec<u8>> {
        if self.catalog_version.get() == 0
            || !receipt_pair_valid(self.command_kind, self.resulting_lifecycle)
        {
            return Err(CatalogError::CorruptMetadata);
        }
        let mut body = Writer::with_capacity(128);
        body.raw(self.cluster_id.as_bytes());
        body.raw(self.operation_id.as_bytes());
        body.u8(self.command_kind);
        body.raw(&self.command_sha);
        body.u64(self.catalog_version.get());
        body.u64(self.index_id.get());
        body.name(&self.resulting_name)?;
        body.u8(self.resulting_lifecycle.tag());
        body.u64(self.resulting_schema_version.get());
        body.raw(&self.resulting_schema_sha);
        wrap(KIND_RECEIPT, &body.out)
    }

    pub(crate) fn decode(bytes: &[u8]) -> CatalogResult<Self> {
        let body = unwrap_record(bytes, KIND_RECEIPT)?;
        let mut reader = Reader::new(body);
        let cluster_id = reader.cid()?;
        let operation_id = reader.op()?;
        let command_kind = reader.u8()?;
        let command_sha = reader.array32()?;
        let catalog_version = CatalogVersion::new(reader.u64()?);
        let index_id = reader.index_id()?;
        let resulting_name = reader.name()?;
        let resulting_lifecycle = IndexLifecycle::from_tag(reader.u8()?)?;
        let resulting_schema_version = reader.schema_version()?;
        let resulting_schema_sha = reader.array32()?;
        reader.expect_end()?;
        if catalog_version.get() == 0 || !receipt_pair_valid(command_kind, resulting_lifecycle) {
            return Err(CatalogError::CorruptMetadata);
        }
        let record = Self {
            cluster_id,
            operation_id,
            command_kind,
            command_sha,
            catalog_version,
            index_id,
            resulting_name,
            resulting_lifecycle,
            resulting_schema_version,
            resulting_schema_sha,
        };
        require_canonical(&record.encode()?, bytes)?;
        Ok(record)
    }
}

/// Compute the SHA-256 of arbitrary bytes (fixtures and the command digest).
pub(crate) fn sha256(bytes: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

// ---------------------------------------------------------------------------
// Kind 6 — Provisioning progress.
// ---------------------------------------------------------------------------

/// Exact canonical bitmap length for a shard count: `ceil(count / 8)`.
pub(crate) fn provisioning_bitmap_len(shard_count: u32) -> CatalogResult<usize> {
    if shard_count == 0 || shard_count > MAX_PROVISIONING_SHARDS {
        return Err(CatalogError::InvalidInput);
    }
    let len = usize::try_from(shard_count.div_ceil(8)).map_err(|_| CatalogError::LimitExceeded)?;
    Ok(len)
}

/// A durable per-index provisioning progress record.
///
/// The record is the replay oracle for confirmed shards: it binds the exact
/// cluster/index, the provisioning operation, the frozen schema and routing, and
/// one canonical bitmap. There is no per-shard receipt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProvisioningRecord {
    pub(crate) cluster_id: ClusterId,
    pub(crate) index_id: IndexId,
    pub(crate) operation: ProvisioningOperationId,
    pub(crate) schema_version: SchemaVersion,
    pub(crate) schema_sha: [u8; 32],
    pub(crate) routing: RoutingTopology,
    pub(crate) bitmap: Vec<u8>,
}

impl ProvisioningRecord {
    /// Begin value: every bit clear.
    pub(crate) fn new(
        cluster_id: ClusterId,
        index_id: IndexId,
        operation: ProvisioningOperationId,
        schema_version: SchemaVersion,
        schema_sha: [u8; 32],
        routing: RoutingTopology,
    ) -> Self {
        let len = usize::try_from(routing.shard_count().div_ceil(8)).unwrap_or(0);
        Self {
            cluster_id,
            index_id,
            operation,
            schema_version,
            schema_sha,
            routing,
            bitmap: vec![0u8; len],
        }
    }

    /// Whether the canonical bitmap marks `shard` confirmed.
    pub(crate) fn bit(&self, shard: u32) -> CatalogResult<bool> {
        if shard >= self.routing.shard_count() {
            return Err(CatalogError::InvalidInput);
        }
        let byte = usize::try_from(shard / 8).map_err(|_| CatalogError::InvalidInput)?;
        let shift = shard % 8;
        let value = self.bitmap.get(byte).ok_or(CatalogError::CorruptMetadata)?;
        Ok((value >> shift) & 1 == 1)
    }

    /// Set one bit. Only a zero bit may change; an already-set bit is a no-op
    /// and no other bit is ever cleared or reordered.
    pub(crate) fn set_bit(&mut self, shard: u32) -> CatalogResult<()> {
        if shard >= self.routing.shard_count() {
            return Err(CatalogError::InvalidInput);
        }
        let byte = usize::try_from(shard / 8).map_err(|_| CatalogError::InvalidInput)?;
        let shift = shard % 8;
        let value = self
            .bitmap
            .get_mut(byte)
            .ok_or(CatalogError::CorruptMetadata)?;
        *value |= 1u8 << shift;
        Ok(())
    }

    /// Whether every shard bit is set.
    pub(crate) fn is_complete(&self) -> bool {
        let count = self.routing.shard_count();
        (0..count).all(|shard| self.bit(shard).unwrap_or(false))
    }

    fn validate_bitmap(&self) -> CatalogResult<()> {
        let expected = provisioning_bitmap_len(self.routing.shard_count())?;
        if self.bitmap.len() != expected || self.bitmap.is_empty() {
            return Err(CatalogError::CorruptMetadata);
        }
        let used = self.routing.shard_count() % 8;
        if used != 0 {
            let mask = (1u8 << used) - 1;
            if self.bitmap[expected - 1] & !mask != 0 {
                return Err(CatalogError::CorruptMetadata);
            }
        }
        Ok(())
    }

    pub(crate) fn encode(&self) -> CatalogResult<Vec<u8>> {
        self.validate_bitmap()?;
        let bitmap_len =
            u16::try_from(self.bitmap.len()).map_err(|_| CatalogError::LimitExceeded)?;
        let shard_count = self.routing.shard_count();
        let mut body = Writer::with_capacity(96 + self.bitmap.len());
        body.raw(self.cluster_id.as_bytes());
        body.u64(self.index_id.get());
        body.raw(self.operation.as_bytes());
        body.u64(self.schema_version.get());
        body.raw(&self.schema_sha);
        body.u32(shard_count);
        body.u16(self.routing.hash_tag());
        body.u64(self.routing.routing_version());
        body.u16(bitmap_len);
        body.raw(&self.bitmap);
        wrap(KIND_PROVISIONING, &body.out)
    }

    pub(crate) fn decode(bytes: &[u8]) -> CatalogResult<Self> {
        let body = unwrap_record(bytes, KIND_PROVISIONING)?;
        let mut reader = Reader::new(body);
        let cluster_id = reader.cid()?;
        let index_id = reader.index_id()?;
        let operation = ProvisioningOperationId::from_bytes({
            let raw = reader.take(16)?;
            let mut array = [0u8; 16];
            array.copy_from_slice(raw);
            array
        })
        .map_err(|_| CatalogError::CorruptMetadata)?;
        let schema_version = reader.schema_version()?;
        let schema_sha = reader.array32()?;
        let shard_count = reader.u32()?;
        let hash_tag = reader.u16()?;
        let routing_version = reader.u64()?;
        let routing = RoutingTopology::decode(shard_count, hash_tag, routing_version)?;
        let bitmap_len = usize::from(reader.u16()?);
        let expected = provisioning_bitmap_len(shard_count)?;
        if bitmap_len != expected {
            return Err(CatalogError::CorruptMetadata);
        }
        let bitmap = reader.take(bitmap_len)?.to_vec();
        reader.expect_end()?;
        let record = Self {
            cluster_id,
            index_id,
            operation,
            schema_version,
            schema_sha,
            routing,
            bitmap,
        };
        record.validate_bitmap()?;
        require_canonical(&record.encode()?, bytes)?;
        Ok(record)
    }
}

// ---------------------------------------------------------------------------
// Kind 7 — Initial and populated grant-allocation domain.
// ---------------------------------------------------------------------------

/// The immutable numeric payload of the latest durable writer grant.
///
/// This is deliberately control-plane agnostic: every identity is its raw
/// big-endian number and the control layer converts those numbers through its
/// own checked newtypes. The catalog codec only enforces structural ranges
/// (nonzero identities, a matching grant pair and a decodable topology).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GrantRecord {
    pub(crate) grant_id: [u8; 16],
    pub(crate) node: u64,
    pub(crate) incarnation: u64,
    pub(crate) assignment_revision: u64,
    pub(crate) schema_version: u64,
    pub(crate) schema_sha: [u8; 32],
    pub(crate) routing_shard_count: u32,
    pub(crate) routing_hash_tag: u16,
    pub(crate) routing_version: u64,
}

/// The durable high-water mark and latest grant for one shard.
///
/// Exactly two shapes exist: the exact 37-byte initial value with both fields
/// absent, and a populated value with both fields present. The empty shape is
/// the byte-for-byte D04-P1 record; a populated record is the only compatible
/// extension and preserves the same kind and key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GrantAllocation {
    pub(crate) cluster_id: ClusterId,
    pub(crate) index_id: IndexId,
    pub(crate) shard: u32,
    pub(crate) recovery_generation: u64,
    pub(crate) highest_epoch: Option<u64>,
    pub(crate) grant: Option<GrantRecord>,
}

impl GrantAllocation {
    pub(crate) fn initial(shard: LogicalShardId) -> Self {
        Self::empty(shard, INITIAL_RECOVERY_GENERATION)
    }

    /// Build an explicitly empty domain at one nonzero recovery generation.
    ///
    /// Generation one is the byte-identical initial value. A later generation
    /// is only valid as the recovery transaction's existing-domain reset.
    pub(crate) fn empty(shard: LogicalShardId, recovery_generation: u64) -> Self {
        Self {
            cluster_id: shard.cluster(),
            index_id: shard.index(),
            shard: shard.shard(),
            recovery_generation,
            highest_epoch: None,
            grant: None,
        }
    }

    /// Build a populated allocation from already-validated numeric fields.
    pub(crate) fn allocated(
        shard: LogicalShardId,
        recovery_generation: u64,
        highest_epoch: u64,
        grant: GrantRecord,
    ) -> Self {
        Self {
            cluster_id: shard.cluster(),
            index_id: shard.index(),
            shard: shard.shard(),
            recovery_generation,
            highest_epoch: Some(highest_epoch),
            grant: Some(grant),
        }
    }

    /// Whether this is the exact initial empty value.
    pub(crate) fn is_empty(&self) -> bool {
        self.highest_epoch.is_none() && self.grant.is_none()
    }

    /// The persisted presence flags for this shape (`0` or `3`).
    pub(crate) fn presence_flags(&self) -> u8 {
        if self.is_empty() {
            ALLOCATION_EMPTY
        } else {
            ALLOCATION_POPULATED
        }
    }

    fn validate(&self) -> CatalogResult<()> {
        match (self.highest_epoch, self.grant) {
            (None, None) => {
                if self.recovery_generation == 0 {
                    return Err(CatalogError::CorruptMetadata);
                }
                Ok(())
            }
            (Some(highest_epoch), Some(grant)) => {
                if self.recovery_generation == 0 || highest_epoch == 0 {
                    return Err(CatalogError::CorruptMetadata);
                }
                let mut expected = [0u8; 16];
                expected[..8].copy_from_slice(&self.recovery_generation.to_be_bytes());
                expected[8..].copy_from_slice(&highest_epoch.to_be_bytes());
                if grant.grant_id != expected
                    || grant.node == 0
                    || grant.incarnation == 0
                    || grant.assignment_revision == 0
                    || grant.schema_version == 0
                {
                    return Err(CatalogError::CorruptMetadata);
                }
                let routing = RoutingTopology::decode(
                    grant.routing_shard_count,
                    grant.routing_hash_tag,
                    grant.routing_version,
                )?;
                if self.shard >= routing.shard_count() {
                    return Err(CatalogError::CorruptMetadata);
                }
                Ok(())
            }
            _ => Err(CatalogError::CorruptMetadata),
        }
    }

    pub(crate) fn encode(&self) -> CatalogResult<Vec<u8>> {
        self.validate()?;
        let mut body = Writer::with_capacity(139);
        body.raw(self.cluster_id.as_bytes());
        body.u64(self.index_id.get());
        body.u32(self.shard);
        body.u64(self.recovery_generation);
        body.u8(self.presence_flags());
        if let (Some(highest_epoch), Some(grant)) = (self.highest_epoch, self.grant) {
            body.u64(highest_epoch);
            body.raw(&grant.grant_id);
            body.u64(grant.node);
            body.u64(grant.incarnation);
            body.u64(grant.assignment_revision);
            body.u64(grant.schema_version);
            body.raw(&grant.schema_sha);
            body.u32(grant.routing_shard_count);
            body.u16(grant.routing_hash_tag);
            body.u64(grant.routing_version);
        }
        wrap(KIND_GRANT, &body.out)
    }

    pub(crate) fn decode(bytes: &[u8]) -> CatalogResult<Self> {
        let body = unwrap_record(bytes, KIND_GRANT)?;
        let mut reader = Reader::new(body);
        let cluster_id = reader.cid()?;
        let index_id = reader.index_id()?;
        let shard = reader.u32()?;
        let recovery_generation = reader.u64()?;
        let presence_flags = reader.u8()?;
        let (highest_epoch, grant) = match presence_flags {
            ALLOCATION_EMPTY => (None, None),
            ALLOCATION_POPULATED => {
                let highest_epoch = reader.u64()?;
                let grant = GrantRecord {
                    grant_id: reader.array16()?,
                    node: reader.u64()?,
                    incarnation: reader.u64()?,
                    assignment_revision: reader.u64()?,
                    schema_version: reader.u64()?,
                    schema_sha: reader.array32()?,
                    routing_shard_count: reader.u32()?,
                    routing_hash_tag: reader.u16()?,
                    routing_version: reader.u64()?,
                };
                (Some(highest_epoch), Some(grant))
            }
            _ => return Err(CatalogError::CorruptMetadata),
        };
        reader.expect_end()?;
        let record = Self {
            cluster_id,
            index_id,
            shard,
            recovery_generation,
            highest_epoch,
            grant,
        };
        record.validate()?;
        require_canonical(&record.encode()?, bytes)?;
        Ok(record)
    }
}

// ---------------------------------------------------------------------------
// Kind 8 — Recovery-control domain.
// ---------------------------------------------------------------------------

/// Parse one canonical recovery-operation pair: source plus checked successor.
fn recovery_pair_target(pair: [u8; 16]) -> CatalogResult<u64> {
    let mut source = [0u8; 8];
    source.copy_from_slice(&pair[..8]);
    let mut target = [0u8; 8];
    target.copy_from_slice(&pair[8..]);
    let source = u64::from_be_bytes(source);
    let target = u64::from_be_bytes(target);
    if source == 0 || target == 0 || source.checked_add(1) != Some(target) {
        return Err(CatalogError::CorruptMetadata);
    }
    Ok(target)
}

fn recovery_pair_source(pair: [u8; 16]) -> u64 {
    let mut source = [0u8; 8];
    source.copy_from_slice(&pair[..8]);
    u64::from_be_bytes(source)
}

/// The durable recovery gate for one shard.
///
/// The exact generation-1 `NORMAL` record with no operation remains the
/// byte-identical initial value. Operational records append the 16-byte
/// `RecoveryOperationId` source/target pair: `FENCING` stores the source
/// generation, while `RECONCILING`, `FINISHING` and a completed `NORMAL` store
/// the checked successor target. No operation is ever present before the first
/// privileged close of ordinary admission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RecoveryControl {
    pub(crate) cluster_id: ClusterId,
    pub(crate) index_id: IndexId,
    pub(crate) shard: u32,
    pub(crate) effective_generation: u64,
    pub(crate) phase: u8,
    pub(crate) operation: Option<[u8; 16]>,
}

impl RecoveryControl {
    pub(crate) fn initial(shard: LogicalShardId) -> Self {
        Self {
            cluster_id: shard.cluster(),
            index_id: shard.index(),
            shard: shard.shard(),
            effective_generation: INITIAL_RECOVERY_GENERATION,
            phase: PHASE_NORMAL,
            operation: None,
        }
    }

    /// Build one operational phase record for the exact typed operation pair.
    ///
    /// `FENCING` keeps the source generation; all later phases advance the
    /// record's effective generation to the checked successor target.
    pub(crate) fn operational(
        shard: LogicalShardId,
        phase: u8,
        operation: [u8; 16],
    ) -> CatalogResult<Self> {
        let target = recovery_pair_target(operation)?;
        let effective_generation = if phase == PHASE_FENCING {
            recovery_pair_source(operation)
        } else {
            target
        };
        let record = Self {
            cluster_id: shard.cluster(),
            index_id: shard.index(),
            shard: shard.shard(),
            effective_generation,
            phase,
            operation: Some(operation),
        };
        record.validate()?;
        Ok(record)
    }

    /// The persisted operation-presence flag (`0` or `1`).
    pub(crate) fn operation_present(&self) -> u8 {
        if self.operation.is_some() {
            OPERATION_PRESENT
        } else {
            OPERATION_ABSENT
        }
    }

    /// The exact operation pair, when one is bound.
    pub(crate) fn operation(&self) -> Option<[u8; 16]> {
        self.operation
    }

    fn validate(&self) -> CatalogResult<()> {
        if !matches!(
            self.phase,
            PHASE_NORMAL | PHASE_FENCING | PHASE_RECONCILING | PHASE_FINISHING
        ) {
            return Err(CatalogError::CorruptMetadata);
        }
        match self.operation {
            None => {
                if self.effective_generation != INITIAL_RECOVERY_GENERATION
                    || self.phase != PHASE_NORMAL
                {
                    return Err(CatalogError::CorruptMetadata);
                }
            }
            Some(pair) => {
                let target = recovery_pair_target(pair)?;
                if self.effective_generation == 0 {
                    return Err(CatalogError::CorruptMetadata);
                }
                if self.phase == PHASE_FENCING {
                    if self.effective_generation != recovery_pair_source(pair) {
                        return Err(CatalogError::CorruptMetadata);
                    }
                } else if self.effective_generation != target {
                    return Err(CatalogError::CorruptMetadata);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn encode(&self) -> CatalogResult<Vec<u8>> {
        self.validate()?;
        let mut body = Writer::with_capacity(38 + if self.operation.is_some() { 16 } else { 0 });
        body.raw(self.cluster_id.as_bytes());
        body.u64(self.index_id.get());
        body.u32(self.shard);
        body.u64(self.effective_generation);
        body.u8(self.phase);
        body.u8(self.operation_present());
        if let Some(operation) = self.operation {
            body.raw(&operation);
        }
        wrap(KIND_RECOVERY, &body.out)
    }

    pub(crate) fn decode(bytes: &[u8]) -> CatalogResult<Self> {
        let body = unwrap_record(bytes, KIND_RECOVERY)?;
        let mut reader = Reader::new(body);
        let cluster_id = reader.cid()?;
        let index_id = reader.index_id()?;
        let shard = reader.u32()?;
        let effective_generation = reader.u64()?;
        let phase = reader.u8()?;
        let operation_present = reader.u8()?;
        let operation = match operation_present {
            OPERATION_ABSENT => None,
            OPERATION_PRESENT => Some(reader.array16()?),
            _ => return Err(CatalogError::CorruptMetadata),
        };
        reader.expect_end()?;
        let record = Self {
            cluster_id,
            index_id,
            shard,
            effective_generation,
            phase,
            operation,
        };
        record.validate()?;
        require_canonical(&record.encode()?, bytes)?;
        Ok(record)
    }
}
