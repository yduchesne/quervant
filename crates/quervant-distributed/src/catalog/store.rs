//! The catalog persistence algorithm (D02 §6.3–6.5).
//!
//! All catalog semantics live here, generic over the narrow [`Kv`] seam. The
//! production [`crate::catalog::etcd::EtcdCatalog`] is a thin owner of
//! `Catalog<EtcdKv>`; test fakes implement the same seam.

use std::time::Duration;

use quervant_core::contract::schema::Schema;

use super::codec::{IndexRecord, MetaRecord, NameRecord, ReceiptRecord, SchemaRecord, sha256};
use super::kv::{
    CompareSpec, Kv, KvFailure, KvPair, RangeReply, RangeSpec, TxnSpec, WriteSpec, prefix_end,
};
use super::schema::SchemaDescriptor;
use super::types::{
    CatalogEntry, CatalogError, CatalogPage, CatalogResult, CatalogVersion, CatalogView, ClusterId,
    EntryVersion, IndexId, IndexLifecycle, IndexMetadata, IndexName, MutationReceipt, OperationId,
    RoutingTopology, SchemaVersion, command_tag,
};

/// Absolute per-public-operation budget.
pub(crate) const OPERATION_BUDGET: Duration = Duration::from_secs(10);

/// The catalog-owned prefix.
pub(crate) const CATALOG_PREFIX: &[u8] = b"/quervant/v1/catalog/";
/// The parent logical cluster namespace (bootstrap probe only).
pub(crate) const NAMESPACE_PREFIX: &[u8] = b"/quervant/v1/";

/// Maximum catalog page size.
pub(crate) const MAX_PAGE: u32 = 32;

pub(crate) fn meta_key() -> Vec<u8> {
    let mut key = CATALOG_PREFIX.to_vec();
    key.extend_from_slice(b"meta");
    key
}

fn indexes_prefix() -> &'static [u8] {
    b"/quervant/v1/catalog/indexes/"
}

fn names_prefix() -> &'static [u8] {
    b"/quervant/v1/catalog/names/"
}

fn schemas_prefix() -> &'static [u8] {
    b"/quervant/v1/catalog/schemas/"
}

fn ops_prefix() -> &'static [u8] {
    b"/quervant/v1/catalog/ops/"
}

pub(crate) fn index_key(id: IndexId) -> Vec<u8> {
    let mut key = indexes_prefix().to_vec();
    key.extend_from_slice(format!("{id}").as_bytes());
    key
}

pub(crate) fn name_key(name: &IndexName) -> Vec<u8> {
    let mut key = names_prefix().to_vec();
    key.extend_from_slice(name.as_str().as_bytes());
    key
}

pub(crate) fn schema_key(id: IndexId, version: SchemaVersion) -> Vec<u8> {
    let mut key = schemas_prefix().to_vec();
    key.extend_from_slice(format!("{id}/{:016x}", version.get()).as_bytes());
    key
}

pub(crate) fn op_key(op: OperationId) -> Vec<u8> {
    let mut key = ops_prefix().to_vec();
    key.extend_from_slice(format!("{op}").as_bytes());
    key
}

fn map_kv(failure: KvFailure) -> CatalogError {
    match failure {
        KvFailure::Deadline => CatalogError::Deadline,
        KvFailure::Unavailable => CatalogError::Unavailable,
        KvFailure::PermissionDenied => CatalogError::PermissionDenied,
        KvFailure::Compacted => CatalogError::SnapshotExpired,
        KvFailure::InvalidResponse => CatalogError::Unavailable,
    }
}

/// Strict absolute-deadline await: checks before polling, uses `timeout_at`,
/// and treats a ready-at-or-after-deadline result as expired.
async fn with_deadline<T, F>(deadline: tokio::time::Instant, future: F) -> Result<T, KvFailure>
where
    F: std::future::Future<Output = Result<T, KvFailure>>,
{
    if tokio::time::Instant::now() >= deadline {
        return Err(KvFailure::Deadline);
    }
    match tokio::time::timeout_at(deadline, future).await {
        Err(_elapsed) => Err(KvFailure::Deadline),
        Ok(result) => {
            if tokio::time::Instant::now() >= deadline {
                return Err(KvFailure::Deadline);
            }
            result
        }
    }
}

/// A validated meta read at one revision.
struct MetaRead {
    view: CatalogView,
    meta_bytes: Vec<u8>,
    meta_mod_revision: i64,
    next_index: u64,
}

impl MetaRead {
    fn catalog_version(&self) -> CatalogVersion {
        self.view.catalog_version()
    }

    fn revision(&self) -> i64 {
        self.view.revision()
    }
}

/// The fully validated state of one existing index at one view.
struct LoadedEntry {
    record: IndexRecord,
    index_pair: KvPair,
    /// Current name binding; absent only for a `Deleted` tombstone whose name
    /// has already been released to a new id.
    name_pair: Option<KvPair>,
    schema_pair: KvPair,
    schema: SchemaDescriptor,
}

impl LoadedEntry {
    fn into_entry(self, cluster_id: ClusterId) -> CatalogEntry {
        CatalogEntry {
            metadata: IndexMetadata {
                cluster_id,
                index_id: self.record.index_id,
                name: self.record.name,
                lifecycle: self.record.lifecycle,
                entry_version: self.record.entry_version,
                schema_version: self.record.schema_version,
                schema_sha: self.record.schema_sha,
                routing: self.record.routing,
            },
            schema: self.schema,
        }
    }
}

/// The atomic catalog store.
pub(crate) struct Catalog<K: Kv> {
    kv: K,
    cluster_id: ClusterId,
    native_id: u64,
    last_header_revision: i64,
}

impl<K: Kv> std::fmt::Debug for Catalog<K> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Catalog")
            .field("cluster_id", &self.cluster_id)
            .field("native_id", &self.native_id)
            .finish_non_exhaustive()
    }
}

impl<K: Kv + Send> Catalog<K> {
    pub(crate) fn new(kv: K, cluster_id: ClusterId, native_id: u64) -> Self {
        Self {
            kv,
            cluster_id,
            native_id,
            last_header_revision: 0,
        }
    }

    fn deadline(&self) -> tokio::time::Instant {
        tokio::time::Instant::now() + OPERATION_BUDGET
    }

    /// The bound logical/physical identity (used only for redacted `Debug`).
    pub(crate) fn identity(&self) -> (ClusterId, u64) {
        (self.cluster_id, self.native_id)
    }

    fn check_identity(&self, view: &CatalogView) -> CatalogResult<()> {
        if view.cluster_id() != self.cluster_id
            || view.native_id() != self.native_id
            || view.revision() <= 0
        {
            return Err(CatalogError::WrongCluster);
        }
        Ok(())
    }

    // -- backend range with strict validation --------------------------------

    async fn range(
        &mut self,
        deadline: tokio::time::Instant,
        spec: RangeSpec,
    ) -> CatalogResult<RangeReply> {
        spec.validate().map_err(map_kv)?;
        let reply = with_deadline(deadline, self.kv.range(spec.clone()))
            .await
            .map_err(map_kv)?;
        let reply = self.validate_range(&spec, reply)?;
        self.last_header_revision = reply.revision;
        Ok(reply)
    }

    fn validate_range(&self, spec: &RangeSpec, reply: RangeReply) -> CatalogResult<RangeReply> {
        if reply.native_cluster_id != self.native_id {
            return Err(CatalogError::WrongCluster);
        }
        if reply.revision <= 0 {
            return Err(CatalogError::Unavailable);
        }
        let limit = usize::try_from(spec.limit).map_err(|_| CatalogError::CorruptMetadata)?;
        if reply.pairs.len() > limit {
            return Err(CatalogError::CorruptMetadata);
        }
        if spec.end.is_none() {
            if reply.more {
                return Err(CatalogError::CorruptMetadata);
            }
        } else if reply.more && reply.pairs.len() != limit {
            return Err(CatalogError::CorruptMetadata);
        }
        let mut previous: Option<Vec<u8>> = None;
        for pair in &reply.pairs {
            if pair.key.is_empty() || pair.value.len() > super::kv::MAX_VALUE_BYTES {
                return Err(CatalogError::CorruptMetadata);
            }
            if pair.create_revision <= 0
                || pair.mod_revision < pair.create_revision
                || pair.version <= 0
                || pair.lease != 0
            {
                return Err(CatalogError::CorruptMetadata);
            }
            if let Some(revision) = spec.revision {
                if pair.mod_revision > revision {
                    return Err(CatalogError::CorruptMetadata);
                }
            } else if pair.mod_revision > reply.revision {
                return Err(CatalogError::CorruptMetadata);
            }
            if pair.key < spec.start {
                return Err(CatalogError::CorruptMetadata);
            }
            if let Some(end) = &spec.end
                && &pair.key >= end
            {
                return Err(CatalogError::CorruptMetadata);
            }
            if let Some(prev) = &previous
                && &pair.key <= prev
            {
                return Err(CatalogError::CorruptMetadata);
            }
            previous = Some(pair.key.clone());
        }
        Ok(reply)
    }

    async fn read_exact(
        &mut self,
        deadline: tokio::time::Instant,
        key: Vec<u8>,
        revision: Option<i64>,
    ) -> CatalogResult<Option<KvPair>> {
        let reply = self
            .range(deadline, RangeSpec::exact(key, revision))
            .await?;
        Ok(reply.pairs.into_iter().next())
    }

    // -- meta ----------------------------------------------------------------

    fn decode_meta(&self, pair: &KvPair, header_revision: i64) -> CatalogResult<MetaRecord> {
        let record = MetaRecord::decode(&pair.value)?;
        if record.cluster_id != self.cluster_id || record.native_etcd_id != self.native_id {
            return Err(CatalogError::WrongCluster);
        }
        if record.next_index == 0 {
            return Err(CatalogError::CorruptMetadata);
        }
        let expected_version = record
            .catalog_version
            .get()
            .checked_add(1)
            .ok_or(CatalogError::CorruptMetadata)?;
        if u64::try_from(pair.version).ok() != Some(expected_version) {
            return Err(CatalogError::CorruptMetadata);
        }
        if pair.mod_revision > header_revision {
            return Err(CatalogError::CorruptMetadata);
        }
        Ok(record)
    }

    async fn read_meta_latest(
        &mut self,
        deadline: tokio::time::Instant,
    ) -> CatalogResult<Option<MetaRead>> {
        let Some(pair) = self.read_exact(deadline, meta_key(), None).await? else {
            return Ok(None);
        };
        let header_revision = self.last_header_revision;
        let record = self.decode_meta(&pair, header_revision)?;
        let view = CatalogView::new(
            self.cluster_id,
            self.native_id,
            header_revision,
            record.catalog_version,
        )?;
        Ok(Some(MetaRead {
            view,
            meta_bytes: pair.value,
            meta_mod_revision: pair.mod_revision,
            next_index: record.next_index,
        }))
    }

    async fn read_meta_at(
        &mut self,
        deadline: tokio::time::Instant,
        view: &CatalogView,
    ) -> CatalogResult<MetaRead> {
        self.check_identity(view)?;
        let Some(pair) = self
            .read_exact(deadline, meta_key(), Some(view.revision()))
            .await?
        else {
            return Err(CatalogError::CorruptMetadata);
        };
        let record = self.decode_meta(&pair, view.revision())?;
        if record.catalog_version != view.catalog_version() {
            return Err(CatalogError::CorruptMetadata);
        }
        Ok(MetaRead {
            view: *view,
            meta_bytes: pair.value,
            meta_mod_revision: pair.mod_revision,
            next_index: record.next_index,
        })
    }

    // -- entry loading -------------------------------------------------------

    async fn load_entry_inner(
        &mut self,
        deadline: tokio::time::Instant,
        view: CatalogView,
        next_index: u64,
        id: IndexId,
        known_name: Option<(KvPair, NameRecord)>,
    ) -> CatalogResult<Option<LoadedEntry>> {
        let revision = view.revision();
        let Some(index_pair) = self
            .read_exact(deadline, index_key(id), Some(revision))
            .await?
        else {
            if id.get() >= next_index {
                return Ok(None);
            }
            return Err(CatalogError::CorruptMetadata);
        };
        let record = IndexRecord::decode(&index_pair.value)?;
        if record.cluster_id != self.cluster_id || record.index_id != id {
            return Err(CatalogError::CorruptMetadata);
        }
        if record.entry_version.get() > view.catalog_version().get() {
            return Err(CatalogError::CorruptMetadata);
        }

        let name_pair = match known_name {
            Some((pair, expected)) => {
                if expected.cluster_id != self.cluster_id
                    || expected.name != record.name
                    || expected.index_id != id
                {
                    return Err(CatalogError::CorruptMetadata);
                }
                Some(pair)
            }
            None => match record.lifecycle {
                IndexLifecycle::Creating | IndexLifecycle::DeletingUnprovisioned => {
                    let pair = self
                        .read_exact(deadline, name_key(&record.name), Some(revision))
                        .await?
                        .ok_or(CatalogError::CorruptMetadata)?;
                    let decoded = NameRecord::decode(&pair.value)?;
                    if decoded.cluster_id != self.cluster_id
                        || decoded.name != record.name
                        || decoded.index_id != id
                    {
                        return Err(CatalogError::CorruptMetadata);
                    }
                    Some(pair)
                }
                IndexLifecycle::Deleted => {
                    // A tombstone may be shadowed by a new id reusing the name.
                    match self
                        .read_exact(deadline, name_key(&record.name), Some(revision))
                        .await?
                    {
                        None => None,
                        Some(pair) => {
                            let decoded = NameRecord::decode(&pair.value)?;
                            if decoded.cluster_id != self.cluster_id {
                                return Err(CatalogError::CorruptMetadata);
                            }
                            if decoded.name == record.name && decoded.index_id == id {
                                // A tombstone must never keep its own binding.
                                return Err(CatalogError::CorruptMetadata);
                            }
                            Some(pair)
                        }
                    }
                }
            },
        };

        let schema_pair = self
            .read_exact(
                deadline,
                schema_key(id, record.schema_version),
                Some(revision),
            )
            .await?
            .ok_or(CatalogError::CorruptMetadata)?;
        let schema_record = SchemaRecord::decode(&schema_pair.value)?;
        if schema_record.cluster_id != self.cluster_id
            || schema_record.index_id != id
            || schema_record.schema_version != record.schema_version
            || schema_record.schema_sha != record.schema_sha
        {
            return Err(CatalogError::CorruptMetadata);
        }
        let schema =
            SchemaDescriptor::decode_with_sha(&schema_record.descriptor, &record.schema_sha)?;

        Ok(Some(LoadedEntry {
            record,
            index_pair,
            name_pair,
            schema_pair,
            schema,
        }))
    }

    // -- public reads --------------------------------------------------------

    pub(crate) async fn open(kv: K, cluster_id: ClusterId, native_id: u64) -> CatalogResult<Self> {
        let mut catalog = Self::new(kv, cluster_id, native_id);
        let deadline = catalog.deadline();
        match catalog.read_meta_latest(deadline).await? {
            Some(meta) => {
                catalog.last_header_revision = meta.revision();
                Ok(catalog)
            }
            None => {
                let probe = catalog
                    .range(deadline, RangeSpec::prefix(CATALOG_PREFIX, None, 1))
                    .await?;
                if probe.pairs.is_empty() {
                    Err(CatalogError::NotInitialized)
                } else {
                    Err(CatalogError::CorruptMetadata)
                }
            }
        }
    }

    pub(crate) async fn bootstrap_new(
        kv: K,
        cluster_id: ClusterId,
        native_id: u64,
    ) -> CatalogResult<Self> {
        let mut catalog = Self::new(kv, cluster_id, native_id);
        let deadline = catalog.deadline();
        let probe = catalog
            .range(deadline, RangeSpec::prefix(NAMESPACE_PREFIX, None, 1))
            .await?;
        let probe_revision = catalog.last_header_revision;
        if !probe.pairs.is_empty() {
            return match catalog.read_meta_latest(deadline).await? {
                Some(_) => Err(CatalogError::AlreadyInitialized),
                None => Err(CatalogError::CorruptMetadata),
            };
        }

        let record = MetaRecord {
            cluster_id,
            native_etcd_id: native_id,
            next_index: 1,
            catalog_version: CatalogVersion::new(0),
        };
        let spec = TxnSpec {
            compares: vec![CompareSpec::PrefixVersionZero(NAMESPACE_PREFIX.to_vec())],
            success: vec![WriteSpec::Put(meta_key(), record.encode()?)],
        };
        spec.validate().map_err(map_kv)?;
        if tokio::time::Instant::now() >= deadline {
            return Err(CatalogError::Deadline);
        }
        let outcome = tokio::time::timeout_at(deadline, catalog.kv.txn(spec)).await;
        let reply = match outcome {
            Err(_elapsed) => return Err(CatalogError::BootstrapAmbiguous),
            Ok(Err(_failure)) => return Err(CatalogError::BootstrapAmbiguous),
            Ok(Ok(reply)) => reply,
        };
        if reply.native_cluster_id != native_id
            || reply.revision <= probe_revision
            || tokio::time::Instant::now() >= deadline
        {
            return Err(CatalogError::BootstrapAmbiguous);
        }
        if !reply.succeeded {
            return Err(CatalogError::Conflict);
        }
        match catalog.read_meta_latest(deadline).await {
            Ok(Some(meta)) if meta.view.cluster_id() == cluster_id => {
                catalog.last_header_revision = meta.revision();
                Ok(catalog)
            }
            _ => Err(CatalogError::BootstrapAmbiguous),
        }
    }

    pub(crate) async fn view(&mut self) -> CatalogResult<CatalogView> {
        let deadline = self.deadline();
        let meta = self
            .read_meta_latest(deadline)
            .await?
            .ok_or(CatalogError::NotInitialized)?;
        Ok(meta.view)
    }

    pub(crate) async fn get_by_id(
        &mut self,
        view: &CatalogView,
        id: IndexId,
    ) -> CatalogResult<Option<CatalogEntry>> {
        let deadline = self.deadline();
        let meta = self.read_meta_at(deadline, view).await?;
        match self
            .load_entry_inner(deadline, *view, meta.next_index, id, None)
            .await?
        {
            Some(loaded) => Ok(Some(loaded.into_entry(self.cluster_id))),
            None => Ok(None),
        }
    }

    pub(crate) async fn get_by_name(
        &mut self,
        view: &CatalogView,
        name: &IndexName,
    ) -> CatalogResult<Option<CatalogEntry>> {
        let deadline = self.deadline();
        let meta = self.read_meta_at(deadline, view).await?;
        let Some(pair) = self
            .read_exact(deadline, name_key(name), Some(view.revision()))
            .await?
        else {
            return Ok(None);
        };
        let binding = NameRecord::decode(&pair.value)?;
        if binding.cluster_id != self.cluster_id || &binding.name != name {
            return Err(CatalogError::CorruptMetadata);
        }
        if binding.index_id.get() >= meta.next_index {
            return Err(CatalogError::CorruptMetadata);
        }
        let loaded = self
            .load_entry_inner(
                deadline,
                *view,
                meta.next_index,
                binding.index_id,
                Some((pair, binding)),
            )
            .await?
            .ok_or(CatalogError::CorruptMetadata)?;
        if loaded.record.name != *name || loaded.record.lifecycle == IndexLifecycle::Deleted {
            return Err(CatalogError::CorruptMetadata);
        }
        Ok(Some(loaded.into_entry(self.cluster_id)))
    }

    pub(crate) async fn list_page(
        &mut self,
        view: &CatalogView,
        after: Option<IndexId>,
        limit: u32,
    ) -> CatalogResult<CatalogPage> {
        if limit == 0 || limit > MAX_PAGE {
            return Err(CatalogError::InvalidInput);
        }
        let deadline = self.deadline();
        let meta = self.read_meta_at(deadline, view).await?;
        let first_expected = match after {
            None => 1u64,
            Some(id) => id.get().checked_add(1).ok_or(CatalogError::LimitExceeded)?,
        };
        let remaining = meta.next_index.saturating_sub(first_expected);
        if remaining == 0 {
            return Ok(CatalogPage::new(*view, Vec::new(), None));
        }
        let want = (u64::from(limit) + 1).min(remaining);
        let want_usize = usize::try_from(want).map_err(|_| CatalogError::LimitExceeded)?;
        let start = match after {
            None => indexes_prefix().to_vec(),
            Some(id) => {
                let mut key = index_key(id);
                key.push(0x00);
                key
            }
        };
        let spec = RangeSpec::bounded(
            start,
            prefix_end(indexes_prefix()),
            Some(view.revision()),
            i64::try_from(want).map_err(|_| CatalogError::LimitExceeded)?,
        );
        let reply = self.range(deadline, spec).await?;
        if reply.pairs.len() != want_usize {
            return Err(CatalogError::CorruptMetadata);
        }
        if reply.more != (remaining > want) {
            return Err(CatalogError::CorruptMetadata);
        }
        let mut entries = Vec::with_capacity(limit as usize);
        let mut last_returned: Option<IndexId> = None;
        for (index, pair) in reply.pairs.iter().enumerate() {
            let expected = first_expected
                .checked_add(index as u64)
                .ok_or(CatalogError::CorruptMetadata)?;
            let expected_id = IndexId::new(expected).map_err(|_| CatalogError::CorruptMetadata)?;
            let raw_key = format!("/quervant/v1/catalog/indexes/{expected_id}");
            if pair.key != raw_key.as_bytes() {
                return Err(CatalogError::CorruptMetadata);
            }
            let record = IndexRecord::decode(&pair.value)?;
            if record.cluster_id != self.cluster_id || record.index_id != expected_id {
                return Err(CatalogError::CorruptMetadata);
            }
            if record.entry_version.get() > view.catalog_version().get() {
                return Err(CatalogError::CorruptMetadata);
            }
            if index < limit as usize {
                let loaded = self
                    .load_entry_inner(deadline, *view, meta.next_index, expected_id, None)
                    .await?
                    .ok_or(CatalogError::CorruptMetadata)?;
                if loaded.index_pair.mod_revision != pair.mod_revision {
                    return Err(CatalogError::CorruptMetadata);
                }
                entries.push(loaded.into_entry(self.cluster_id));
                last_returned = Some(expected_id);
            }
        }
        let next_after = if want > u64::from(limit) {
            last_returned
        } else {
            None
        };
        Ok(CatalogPage::new(*view, entries, next_after))
    }

    pub(crate) async fn get_schema(
        &mut self,
        view: &CatalogView,
        id: IndexId,
        version: SchemaVersion,
    ) -> CatalogResult<Option<SchemaDescriptor>> {
        let deadline = self.deadline();
        let meta = self.read_meta_at(deadline, view).await?;
        let Some(index_pair) = self
            .read_exact(deadline, index_key(id), Some(view.revision()))
            .await?
        else {
            if id.get() >= meta.next_index {
                return Ok(None);
            }
            return Err(CatalogError::CorruptMetadata);
        };
        let record = IndexRecord::decode(&index_pair.value)?;
        if record.cluster_id != self.cluster_id || record.index_id != id {
            return Err(CatalogError::CorruptMetadata);
        }
        if version.get() > record.schema_version.get() {
            return Ok(None);
        }
        let Some(pair) = self
            .read_exact(deadline, schema_key(id, version), Some(view.revision()))
            .await?
        else {
            return Err(CatalogError::CorruptMetadata);
        };
        let schema_record = SchemaRecord::decode(&pair.value)?;
        if schema_record.cluster_id != self.cluster_id
            || schema_record.index_id != id
            || schema_record.schema_version != version
        {
            return Err(CatalogError::CorruptMetadata);
        }
        if version == record.schema_version && schema_record.schema_sha != record.schema_sha {
            return Err(CatalogError::CorruptMetadata);
        }
        Ok(Some(SchemaDescriptor::decode_with_sha(
            &schema_record.descriptor,
            &schema_record.schema_sha,
        )?))
    }

    async fn read_receipt(
        &mut self,
        deadline: tokio::time::Instant,
        view: &CatalogView,
        next_index: u64,
        op: OperationId,
    ) -> CatalogResult<Option<ReceiptRecord>> {
        let Some(pair) = self
            .read_exact(deadline, op_key(op), Some(view.revision()))
            .await?
        else {
            return Ok(None);
        };
        let receipt = ReceiptRecord::decode(&pair.value)?;
        if receipt.cluster_id != self.cluster_id || receipt.operation_id != op {
            return Err(CatalogError::CorruptMetadata);
        }
        if receipt.index_id.get() >= next_index {
            return Err(CatalogError::CorruptMetadata);
        }
        let index_pair = self
            .read_exact(deadline, index_key(receipt.index_id), Some(view.revision()))
            .await?
            .ok_or(CatalogError::CorruptMetadata)?;
        let record = IndexRecord::decode(&index_pair.value)?;
        if record.cluster_id != self.cluster_id || record.index_id != receipt.index_id {
            return Err(CatalogError::CorruptMetadata);
        }
        if record.entry_version.get() < receipt.catalog_version.get() {
            return Err(CatalogError::CorruptMetadata);
        }
        if receipt.resulting_schema_version.get() > record.schema_version.get() {
            return Err(CatalogError::CorruptMetadata);
        }
        if receipt.resulting_schema_version == record.schema_version
            && receipt.resulting_schema_sha != record.schema_sha
        {
            return Err(CatalogError::CorruptMetadata);
        }
        Ok(Some(receipt))
    }

    pub(crate) async fn get_receipt(
        &mut self,
        view: &CatalogView,
        op: OperationId,
    ) -> CatalogResult<Option<MutationReceipt>> {
        let deadline = self.deadline();
        let meta = self.read_meta_at(deadline, view).await?;
        Ok(self
            .read_receipt(deadline, view, meta.next_index, op)
            .await?
            .map(to_receipt))
    }

    // -- mutations -----------------------------------------------------------

    pub(crate) async fn create(
        &mut self,
        op: OperationId,
        name: IndexName,
        schema: &Schema,
        shard_count: u32,
    ) -> CatalogResult<MutationReceipt> {
        let descriptor = SchemaDescriptor::from_schema(schema)?;
        let routing = RoutingTopology::new(shard_count)?;
        let command = Command::Create {
            name,
            shard_count,
            descriptor: descriptor.bytes().to_vec(),
        };
        self.mutate(op, command, Some((descriptor, routing))).await
    }

    pub(crate) async fn rename(
        &mut self,
        op: OperationId,
        id: IndexId,
        expected: EntryVersion,
        new_name: IndexName,
    ) -> CatalogResult<MutationReceipt> {
        self.mutate(
            op,
            Command::Rename {
                id,
                expected,
                new_name,
            },
            None,
        )
        .await
    }

    pub(crate) async fn replace_schema(
        &mut self,
        op: OperationId,
        id: IndexId,
        expected: EntryVersion,
        schema: &Schema,
    ) -> CatalogResult<MutationReceipt> {
        let descriptor = SchemaDescriptor::from_schema(schema)?;
        self.mutate(
            op,
            Command::ReplaceSchema {
                id,
                expected,
                descriptor: descriptor.bytes().to_vec(),
            },
            Some((descriptor, RoutingTopology::new(1)?)),
        )
        .await
    }

    pub(crate) async fn begin_delete_unprovisioned(
        &mut self,
        op: OperationId,
        id: IndexId,
        expected: EntryVersion,
    ) -> CatalogResult<MutationReceipt> {
        self.mutate(op, Command::BeginDeleteUnprovisioned { id, expected }, None)
            .await
    }

    pub(crate) async fn finish_delete_unprovisioned(
        &mut self,
        op: OperationId,
        id: IndexId,
        expected: EntryVersion,
    ) -> CatalogResult<MutationReceipt> {
        self.mutate(
            op,
            Command::FinishDeleteUnprovisioned { id, expected },
            None,
        )
        .await
    }

    async fn mutate(
        &mut self,
        op: OperationId,
        command: Command,
        prepared: Option<(SchemaDescriptor, RoutingTopology)>,
    ) -> CatalogResult<MutationReceipt> {
        let deadline = self.deadline();
        let digest = command.digest(self.cluster_id, op);

        let meta = self
            .read_meta_latest(deadline)
            .await?
            .ok_or(CatalogError::NotInitialized)?;

        if let Some(receipt) = self
            .read_receipt(deadline, &meta.view, meta.next_index, op)
            .await?
        {
            if receipt.command_kind != command.tag() || receipt.command_sha != digest {
                return Err(CatalogError::OperationConflict);
            }
            return Ok(to_receipt(receipt));
        }

        let next_version = meta.catalog_version().checked_next()?;
        let plan = self
            .plan(
                command,
                &meta,
                &op,
                digest,
                next_version,
                prepared,
                deadline,
            )
            .await?;

        let spec = TxnSpec {
            compares: plan.compares,
            success: plan.writes,
        };
        spec.validate().map_err(map_kv)?;

        if tokio::time::Instant::now() >= deadline {
            return Err(CatalogError::Deadline);
        }
        let outcome = tokio::time::timeout_at(deadline, self.kv.txn(spec)).await;
        let reply = match outcome {
            Err(_elapsed) => return Err(CatalogError::AmbiguousWrite(op)),
            Ok(Err(_failure)) => return Err(CatalogError::AmbiguousWrite(op)),
            Ok(Ok(reply)) => reply,
        };
        if reply.native_cluster_id != self.native_id
            || reply.revision <= meta.revision()
            || tokio::time::Instant::now() >= deadline
        {
            return Err(CatalogError::AmbiguousWrite(op));
        }
        if !reply.succeeded {
            return Err(CatalogError::Conflict);
        }
        Ok(to_receipt(plan.receipt))
    }

    #[allow(clippy::too_many_arguments)]
    async fn plan(
        &mut self,
        command: Command,
        meta: &MetaRead,
        op: &OperationId,
        digest: [u8; 32],
        next_version: CatalogVersion,
        prepared: Option<(SchemaDescriptor, RoutingTopology)>,
        deadline: tokio::time::Instant,
    ) -> CatalogResult<MutationPlan> {
        let common = |meta: &MetaRead, op: &OperationId| {
            vec![
                CompareSpec::ModRevisionEq(meta_key(), meta.meta_mod_revision),
                CompareSpec::ValueEq(meta_key(), meta.meta_bytes.clone()),
                CompareSpec::VersionEq(op_key(*op), 0),
            ]
        };
        let new_entry_version =
            || EntryVersion::new(next_version.get()).map_err(|_| CatalogError::LimitExceeded);
        match command {
            Command::Create {
                name,
                shard_count: _,
                descriptor: _,
            } => {
                let (descriptor, routing) = prepared.ok_or(CatalogError::InvalidInput)?;
                let new_id_raw = meta.next_index;
                let new_id = IndexId::new(new_id_raw).map_err(|_| CatalogError::LimitExceeded)?;
                let advanced = new_id_raw
                    .checked_add(1)
                    .ok_or(CatalogError::LimitExceeded)?;

                if let Some(pair) = self
                    .read_exact(deadline, name_key(&name), Some(meta.revision()))
                    .await?
                {
                    let binding = NameRecord::decode(&pair.value)?;
                    if binding.cluster_id != self.cluster_id || binding.name != name {
                        return Err(CatalogError::CorruptMetadata);
                    }
                    let existing = self
                        .read_exact(deadline, index_key(binding.index_id), Some(meta.revision()))
                        .await?
                        .ok_or(CatalogError::CorruptMetadata)?;
                    let record = IndexRecord::decode(&existing.value)?;
                    if record.lifecycle == IndexLifecycle::Deleted {
                        return Err(CatalogError::CorruptMetadata);
                    }
                    return Err(CatalogError::NameConflict);
                }
                for key in [
                    index_key(new_id),
                    schema_key(new_id, SchemaVersion::INITIAL),
                ] {
                    if self
                        .read_exact(deadline, key, Some(meta.revision()))
                        .await?
                        .is_some()
                    {
                        return Err(CatalogError::CorruptMetadata);
                    }
                }

                let index = IndexRecord {
                    cluster_id: self.cluster_id,
                    index_id: new_id,
                    name: name.clone(),
                    lifecycle: IndexLifecycle::Creating,
                    entry_version: new_entry_version()?,
                    schema_version: SchemaVersion::INITIAL,
                    schema_sha: *descriptor.sha(),
                    routing,
                };
                let name_record = NameRecord {
                    cluster_id: self.cluster_id,
                    name: name.clone(),
                    index_id: new_id,
                };
                let schema_record = SchemaRecord {
                    cluster_id: self.cluster_id,
                    index_id: new_id,
                    schema_version: SchemaVersion::INITIAL,
                    descriptor: descriptor.bytes().to_vec(),
                    schema_sha: *descriptor.sha(),
                };
                let meta_record =
                    build_meta(self.cluster_id, self.native_id, advanced, next_version);
                let receipt = ReceiptRecord {
                    cluster_id: self.cluster_id,
                    operation_id: *op,
                    command_kind: command_tag::CREATE,
                    command_sha: digest,
                    catalog_version: next_version,
                    index_id: new_id,
                    resulting_name: name.clone(),
                    resulting_lifecycle: IndexLifecycle::Creating,
                    resulting_schema_version: SchemaVersion::INITIAL,
                    resulting_schema_sha: *descriptor.sha(),
                };
                let mut compares = common(meta, op);
                compares.push(CompareSpec::VersionEq(name_key(&name), 0));
                compares.push(CompareSpec::VersionEq(index_key(new_id), 0));
                compares.push(CompareSpec::VersionEq(
                    schema_key(new_id, SchemaVersion::INITIAL),
                    0,
                ));
                Ok(MutationPlan {
                    compares,
                    writes: vec![
                        WriteSpec::Put(meta_key(), meta_record.encode()?),
                        WriteSpec::Put(index_key(new_id), index.encode()?),
                        WriteSpec::Put(name_key(&name), name_record.encode()?),
                        WriteSpec::Put(
                            schema_key(new_id, SchemaVersion::INITIAL),
                            schema_record.encode()?,
                        ),
                        WriteSpec::Put(op_key(*op), receipt.encode()?),
                    ],
                    receipt,
                })
            }
            Command::Rename {
                id,
                expected,
                new_name,
            } => {
                let loaded = self
                    .load_entry_inner(deadline, meta.view, meta.next_index, id, None)
                    .await?
                    .ok_or(CatalogError::NotFound)?;
                if loaded.record.entry_version != expected {
                    return Err(CatalogError::StaleEntry);
                }
                if loaded.record.lifecycle != IndexLifecycle::Creating {
                    return Err(CatalogError::InvalidLifecycle);
                }
                if loaded.record.name == new_name {
                    return Err(CatalogError::InvalidInput);
                }
                if let Some(pair) = self
                    .read_exact(deadline, name_key(&new_name), Some(meta.revision()))
                    .await?
                {
                    let binding = NameRecord::decode(&pair.value)?;
                    if binding.cluster_id != self.cluster_id || binding.name != new_name {
                        return Err(CatalogError::CorruptMetadata);
                    }
                    return Err(CatalogError::NameConflict);
                }
                let old_name = loaded.record.name.clone();
                let old_name_pair = loaded
                    .name_pair
                    .clone()
                    .ok_or(CatalogError::CorruptMetadata)?;
                let updated = IndexRecord {
                    name: new_name.clone(),
                    entry_version: new_entry_version()?,
                    ..loaded.record.clone()
                };
                let new_name_record = NameRecord {
                    cluster_id: self.cluster_id,
                    name: new_name.clone(),
                    index_id: id,
                };
                let receipt = ReceiptRecord {
                    cluster_id: self.cluster_id,
                    operation_id: *op,
                    command_kind: command_tag::RENAME,
                    command_sha: digest,
                    catalog_version: next_version,
                    index_id: id,
                    resulting_name: new_name.clone(),
                    resulting_lifecycle: IndexLifecycle::Creating,
                    resulting_schema_version: loaded.record.schema_version,
                    resulting_schema_sha: loaded.record.schema_sha,
                };
                let mut compares = common(meta, op);
                compares.push(CompareSpec::ModRevisionEq(
                    index_key(id),
                    loaded.index_pair.mod_revision,
                ));
                compares.push(CompareSpec::ModRevisionEq(
                    name_key(&old_name),
                    old_name_pair.mod_revision,
                ));
                compares.push(CompareSpec::ModRevisionEq(
                    schema_key(id, loaded.record.schema_version),
                    loaded.schema_pair.mod_revision,
                ));
                compares.push(CompareSpec::VersionEq(name_key(&new_name), 0));
                Ok(MutationPlan {
                    compares,
                    writes: vec![
                        WriteSpec::Put(
                            meta_key(),
                            build_meta(
                                self.cluster_id,
                                self.native_id,
                                meta.next_index,
                                next_version,
                            )
                            .encode()?,
                        ),
                        WriteSpec::Put(index_key(id), updated.encode()?),
                        WriteSpec::DeleteExact(name_key(&old_name)),
                        WriteSpec::Put(name_key(&new_name), new_name_record.encode()?),
                        WriteSpec::Put(op_key(*op), receipt.encode()?),
                    ],
                    receipt,
                })
            }
            Command::ReplaceSchema { id, expected, .. } => {
                let (descriptor, _) = prepared.ok_or(CatalogError::InvalidInput)?;
                let loaded = self
                    .load_entry_inner(deadline, meta.view, meta.next_index, id, None)
                    .await?
                    .ok_or(CatalogError::NotFound)?;
                if loaded.record.entry_version != expected {
                    return Err(CatalogError::StaleEntry);
                }
                if loaded.record.lifecycle != IndexLifecycle::Creating {
                    return Err(CatalogError::InvalidLifecycle);
                }
                if loaded.schema.bytes() == descriptor.bytes() {
                    return Err(CatalogError::InvalidInput);
                }
                let new_schema_version = loaded.record.schema_version.checked_next()?;
                if self
                    .read_exact(
                        deadline,
                        schema_key(id, new_schema_version),
                        Some(meta.revision()),
                    )
                    .await?
                    .is_some()
                {
                    return Err(CatalogError::CorruptMetadata);
                }
                let current_name = loaded.record.name.clone();
                let current_name_pair = loaded
                    .name_pair
                    .clone()
                    .ok_or(CatalogError::CorruptMetadata)?;
                let updated = IndexRecord {
                    entry_version: new_entry_version()?,
                    schema_version: new_schema_version,
                    schema_sha: *descriptor.sha(),
                    ..loaded.record.clone()
                };
                let new_schema_record = SchemaRecord {
                    cluster_id: self.cluster_id,
                    index_id: id,
                    schema_version: new_schema_version,
                    descriptor: descriptor.bytes().to_vec(),
                    schema_sha: *descriptor.sha(),
                };
                let receipt = ReceiptRecord {
                    cluster_id: self.cluster_id,
                    operation_id: *op,
                    command_kind: command_tag::REPLACE_SCHEMA,
                    command_sha: digest,
                    catalog_version: next_version,
                    index_id: id,
                    resulting_name: current_name.clone(),
                    resulting_lifecycle: IndexLifecycle::Creating,
                    resulting_schema_version: new_schema_version,
                    resulting_schema_sha: *descriptor.sha(),
                };
                let mut compares = common(meta, op);
                compares.push(CompareSpec::ModRevisionEq(
                    index_key(id),
                    loaded.index_pair.mod_revision,
                ));
                compares.push(CompareSpec::ModRevisionEq(
                    name_key(&current_name),
                    current_name_pair.mod_revision,
                ));
                compares.push(CompareSpec::ModRevisionEq(
                    schema_key(id, loaded.record.schema_version),
                    loaded.schema_pair.mod_revision,
                ));
                compares.push(CompareSpec::VersionEq(
                    schema_key(id, new_schema_version),
                    0,
                ));
                Ok(MutationPlan {
                    compares,
                    writes: vec![
                        WriteSpec::Put(
                            meta_key(),
                            build_meta(
                                self.cluster_id,
                                self.native_id,
                                meta.next_index,
                                next_version,
                            )
                            .encode()?,
                        ),
                        WriteSpec::Put(index_key(id), updated.encode()?),
                        WriteSpec::Put(
                            schema_key(id, new_schema_version),
                            new_schema_record.encode()?,
                        ),
                        WriteSpec::Put(op_key(*op), receipt.encode()?),
                    ],
                    receipt,
                })
            }
            Command::BeginDeleteUnprovisioned { id, expected } => {
                let loaded = self
                    .load_entry_inner(deadline, meta.view, meta.next_index, id, None)
                    .await?
                    .ok_or(CatalogError::NotFound)?;
                if loaded.record.entry_version != expected {
                    return Err(CatalogError::StaleEntry);
                }
                if loaded.record.lifecycle != IndexLifecycle::Creating {
                    return Err(CatalogError::InvalidLifecycle);
                }
                let updated = IndexRecord {
                    lifecycle: IndexLifecycle::DeletingUnprovisioned,
                    entry_version: new_entry_version()?,
                    ..loaded.record.clone()
                };
                self.plan_delete_like(
                    meta,
                    op,
                    digest,
                    next_version,
                    command_tag::BEGIN_DELETE_UNPROVISIONED,
                    IndexLifecycle::DeletingUnprovisioned,
                    loaded,
                    updated,
                    false,
                )
            }
            Command::FinishDeleteUnprovisioned { id, expected } => {
                let loaded = self
                    .load_entry_inner(deadline, meta.view, meta.next_index, id, None)
                    .await?
                    .ok_or(CatalogError::NotFound)?;
                if loaded.record.entry_version != expected {
                    return Err(CatalogError::StaleEntry);
                }
                if loaded.record.lifecycle != IndexLifecycle::DeletingUnprovisioned {
                    return Err(CatalogError::InvalidLifecycle);
                }
                let updated = IndexRecord {
                    lifecycle: IndexLifecycle::Deleted,
                    entry_version: new_entry_version()?,
                    ..loaded.record.clone()
                };
                self.plan_delete_like(
                    meta,
                    op,
                    digest,
                    next_version,
                    command_tag::FINISH_DELETE_UNPROVISIONED,
                    IndexLifecycle::Deleted,
                    loaded,
                    updated,
                    true,
                )
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn plan_delete_like(
        &self,
        meta: &MetaRead,
        op: &OperationId,
        digest: [u8; 32],
        next_version: CatalogVersion,
        command_kind: u8,
        lifecycle: IndexLifecycle,
        loaded: LoadedEntry,
        updated: IndexRecord,
        release_name: bool,
    ) -> CatalogResult<MutationPlan> {
        let id = updated.index_id;
        let old_name = loaded.record.name.clone();
        let old_name_pair = loaded
            .name_pair
            .clone()
            .ok_or(CatalogError::CorruptMetadata)?;
        let new_meta = MetaRecord {
            cluster_id: self.cluster_id,
            native_etcd_id: self.native_id,
            next_index: meta.next_index,
            catalog_version: next_version,
        };
        let receipt = ReceiptRecord {
            cluster_id: self.cluster_id,
            operation_id: *op,
            command_kind,
            command_sha: digest,
            catalog_version: next_version,
            index_id: id,
            resulting_name: old_name.clone(),
            resulting_lifecycle: lifecycle,
            resulting_schema_version: updated.schema_version,
            resulting_schema_sha: updated.schema_sha,
        };
        let compares = vec![
            CompareSpec::ModRevisionEq(meta_key(), meta.meta_mod_revision),
            CompareSpec::ValueEq(meta_key(), meta.meta_bytes.clone()),
            CompareSpec::VersionEq(op_key(*op), 0),
            CompareSpec::ModRevisionEq(index_key(id), loaded.index_pair.mod_revision),
            CompareSpec::ModRevisionEq(name_key(&old_name), old_name_pair.mod_revision),
            CompareSpec::ModRevisionEq(
                schema_key(id, loaded.record.schema_version),
                loaded.schema_pair.mod_revision,
            ),
        ];
        let mut writes = vec![
            WriteSpec::Put(meta_key(), new_meta.encode()?),
            WriteSpec::Put(index_key(id), updated.encode()?),
        ];
        if release_name {
            writes.push(WriteSpec::DeleteExact(name_key(&old_name)));
        }
        writes.push(WriteSpec::Put(op_key(*op), receipt.encode()?));
        Ok(MutationPlan {
            compares,
            writes,
            receipt,
        })
    }
}

struct MutationPlan {
    compares: Vec<CompareSpec>,
    writes: Vec<WriteSpec>,
    receipt: ReceiptRecord,
}

fn to_receipt(record: ReceiptRecord) -> MutationReceipt {
    MutationReceipt {
        cluster_id: record.cluster_id,
        operation_id: record.operation_id,
        command_kind: record.command_kind,
        command_sha: record.command_sha,
        catalog_version: record.catalog_version,
        index_id: record.index_id,
        resulting_name: record.resulting_name,
        resulting_lifecycle: record.resulting_lifecycle,
        resulting_schema_version: record.resulting_schema_version,
        resulting_schema_sha: record.resulting_schema_sha,
    }
}

fn build_meta(
    cluster_id: ClusterId,
    native_id: u64,
    next_index: u64,
    catalog_version: CatalogVersion,
) -> MetaRecord {
    MetaRecord {
        cluster_id,
        native_etcd_id: native_id,
        next_index,
        catalog_version,
    }
}

// ---------------------------------------------------------------------------
// Command + canonical digest (§5.4).
// ---------------------------------------------------------------------------

const COMMAND_DOMAIN: &[u8] = b"quervant-catalog-command-v1\0";

/// The canonical mutation command with its exact digest body.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Command {
    Create {
        name: IndexName,
        shard_count: u32,
        descriptor: Vec<u8>,
    },
    Rename {
        id: IndexId,
        expected: EntryVersion,
        new_name: IndexName,
    },
    ReplaceSchema {
        id: IndexId,
        expected: EntryVersion,
        descriptor: Vec<u8>,
    },
    BeginDeleteUnprovisioned {
        id: IndexId,
        expected: EntryVersion,
    },
    FinishDeleteUnprovisioned {
        id: IndexId,
        expected: EntryVersion,
    },
}

impl Command {
    fn tag(&self) -> u8 {
        match self {
            Self::Create { .. } => command_tag::CREATE,
            Self::Rename { .. } => command_tag::RENAME,
            Self::ReplaceSchema { .. } => command_tag::REPLACE_SCHEMA,
            Self::BeginDeleteUnprovisioned { .. } => command_tag::BEGIN_DELETE_UNPROVISIONED,
            Self::FinishDeleteUnprovisioned { .. } => command_tag::FINISH_DELETE_UNPROVISIONED,
        }
    }

    fn digest(&self, cluster_id: ClusterId, op: OperationId) -> [u8; 32] {
        let mut bytes = Vec::with_capacity(192);
        bytes.extend_from_slice(COMMAND_DOMAIN);
        bytes.extend_from_slice(cluster_id.as_bytes());
        bytes.extend_from_slice(op.as_bytes());
        bytes.push(self.tag());
        match self {
            Self::Create {
                name,
                shard_count,
                descriptor,
            } => {
                push_name(&mut bytes, name);
                bytes.extend_from_slice(&shard_count.to_be_bytes());
                push_len_prefixed(&mut bytes, descriptor);
            }
            Self::Rename {
                id,
                expected,
                new_name,
            } => {
                bytes.extend_from_slice(&id.get().to_be_bytes());
                bytes.extend_from_slice(&expected.get().to_be_bytes());
                push_name(&mut bytes, new_name);
            }
            Self::ReplaceSchema {
                id,
                expected,
                descriptor,
            } => {
                bytes.extend_from_slice(&id.get().to_be_bytes());
                bytes.extend_from_slice(&expected.get().to_be_bytes());
                push_len_prefixed(&mut bytes, descriptor);
            }
            Self::BeginDeleteUnprovisioned { id, expected }
            | Self::FinishDeleteUnprovisioned { id, expected } => {
                bytes.extend_from_slice(&id.get().to_be_bytes());
                bytes.extend_from_slice(&expected.get().to_be_bytes());
            }
        }
        sha256(&bytes)
    }
}

fn push_name(bytes: &mut Vec<u8>, name: &IndexName) {
    let raw = name.as_str().as_bytes();
    bytes.push(u8::try_from(raw.len()).unwrap_or(0));
    bytes.extend_from_slice(raw);
}

fn push_len_prefixed(bytes: &mut Vec<u8>, payload: &[u8]) {
    bytes.extend_from_slice(
        &u32::try_from(payload.len())
            .unwrap_or(u32::MAX)
            .to_be_bytes(),
    );
    bytes.extend_from_slice(payload);
}
