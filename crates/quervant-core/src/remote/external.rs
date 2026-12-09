//! Cluster-neutral external publication preparation (D04-F).
//!
//! This module owns the core seam used by an externally authorized Publication
//! Authority. It knows nothing about cluster identity, etcd, grants, ownership
//! epochs, recovery generations or publication identities.
//!
//! Two distinct lifecycles exist:
//!
//! * [`ExternalPublicationWriter`] prepares immutable data from an explicit base
//!   (`Empty` or an exact committed [`RemoteGeneration`]). It never writes a
//!   remote pointer, never lists storage and never discovers a base.
//! * [`ExternalGenerationReader`] and [`verify_remote_generation`] independently
//!   verify and materialize **exactly** one caller-selected generation.
//!
//! Preserved unchanged: the standalone [`super::RemoteIndexWriter`], its remote
//! `index/CURRENT`, the local `CurrentPointer` v1 codec, and every segment,
//! binary manifest and mutation-state byte.
//!
//! ```text
//! open_from_base(Empty|Committed)  -> private local FsDirectory workspace
//!   prepare_commit                 -> IndexWriter::commit (local CURRENT)
//!                                  -> preflight candidate (schema/keys/limits)
//!                                  -> bounded per-object verified upload
//!                                  -> PreparedGeneration (base + candidate)
//! confirm_publication              -> local transition only (no remote write)
//! ```

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use quervant_objectstore::{
    ContentDescriptor, ContentDigest, DigestAlgorithm, ObjectKey, ObjectStore,
};

use crate::analysis::AnalyzerRegistry;
use crate::contract::document::{Document, MutationRequest, MutationResponse};
use crate::contract::mutation::{
    DocumentPatch, MutationBatch, MutationBatchResponse, QueryMutationSelector,
};
use crate::contract::schema::Schema;
use crate::index::support;
use crate::index::{
    CURRENT_KEY, CURRENT_MAX_BYTES, CurrentPointer, FlushOutcome, Index, IndexError, IndexLimits,
    IndexResult, IndexWriter, PitHandle, ReaderSnapshot, manifest_key_for, segment_key_for_hex,
    state_key_for_hex,
};
use crate::segment::Manifest;
use crate::storage::cache::StagedWriter;
use crate::storage::{
    Directory, FsDirectory, PinnedSegment, SegmentCache, SegmentDescriptor, StorageError,
    StorageKey, StorageOp,
};

use super::config::{RemoteConfig, RemoteKeyPrefix, RemoteTransferConfig};
use super::publication;
use super::transfer::{self, TransferBudget, TransferStats};
use super::{WRITER_SEQ, cache_config};

fn corrupt(detail: impl Into<String>) -> IndexError {
    IndexError::CorruptCommittedState {
        detail: detail.into(),
    }
}

fn invalid(detail: impl Into<String>) -> IndexError {
    IndexError::InvalidConfiguration {
        detail: detail.into(),
    }
}

fn recovery_error() -> IndexError {
    IndexError::RecoveryRequired {
        detail: "external publication mode requires a fresh externally validated base".to_owned(),
    }
}

/// The canonical data-manifest key for an external generation.
///
/// The key binds both the positive generation and the exact manifest digest, so
/// two legitimate candidates for the same successor generation occupy different
/// immutable names. No caller-supplied path is ever accepted.
fn external_manifest_key(generation: u64, digest: ContentDigest) -> String {
    format!(
        "index/manifests/g-{generation:016x}-{}.manifest",
        digest.to_hex()
    )
}

/// A positive generation together with the exact descriptor of its manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteGeneration {
    generation: u64,
    manifest: ContentDescriptor,
}

impl RemoteGeneration {
    /// Validate and construct a remote generation identity.
    ///
    /// Rejects generation zero, a zero-length manifest and an unsupported
    /// digest algorithm. A caller can never supply an arbitrary manifest path:
    /// the key is always derived from these fields.
    pub fn new(generation: u64, manifest: ContentDescriptor) -> IndexResult<Self> {
        if generation == 0 {
            return Err(invalid("remote generation must be >= 1"));
        }
        if manifest.length == 0 {
            return Err(invalid("remote manifest length must be nonzero"));
        }
        if manifest.digest.algorithm() != DigestAlgorithm::Sha256V1 {
            return Err(invalid("remote manifest digest must be sha256-v1"));
        }
        Ok(Self {
            generation,
            manifest,
        })
    }

    /// The positive generation.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// The exact manifest descriptor.
    #[must_use]
    pub const fn manifest(&self) -> ContentDescriptor {
        self.manifest
    }

    /// The checked successor generation.
    ///
    /// Returns [`IndexError::GenerationOverflow`] at `u64::MAX`; the generation
    /// space is never wrapped.
    pub fn successor_generation(&self) -> IndexResult<u64> {
        self.generation
            .checked_add(1)
            .ok_or(IndexError::GenerationOverflow)
    }

    /// The canonical external manifest key derived from generation and digest.
    pub fn manifest_key(&self) -> IndexResult<StorageKey> {
        StorageKey::parse(external_manifest_key(self.generation, self.manifest.digest))
            .map_err(IndexError::from)
    }
}

/// The explicit base a writer opened from.
///
/// `Empty` is only ever selected by the caller; absence of a remote pointer is
/// never inferred as emptiness. `Committed` identifies the exact generation and
/// manifest descriptor that must be hydrated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteBaseGeneration {
    /// A fresh index with no committed generation.
    Empty,
    /// Exactly one committed remote generation.
    Committed(RemoteGeneration),
}

/// The result of one preparation attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreparationOutcome {
    /// The writer had nothing new to commit: no local commit, no object writes
    /// and no remote request were performed.
    NoChange,
    /// Exactly one locally committed candidate now awaits external publication.
    Prepared(PreparedGeneration),
}

/// The exact base and candidate of one locally prepared publication attempt.
///
/// It carries identifiers only: no bulk bytes and no trusted dependency
/// inventory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedGeneration {
    base: RemoteBaseGeneration,
    candidate: RemoteGeneration,
}

impl PreparedGeneration {
    /// The exact base this candidate was prepared from.
    #[must_use]
    pub const fn base(&self) -> &RemoteBaseGeneration {
        &self.base
    }

    /// The exact candidate generation and manifest descriptor.
    #[must_use]
    pub const fn candidate(&self) -> &RemoteGeneration {
        &self.candidate
    }
}

/// The local lifecycle of one external writer.
#[derive(Debug, Clone)]
enum LifecycleState {
    /// Ordinary core operations are admitted.
    Usable,
    /// Exactly one candidate awaits external confirmation.
    AwaitingPublication(PreparedGeneration),
    /// Publication was rejected, cancelled or unresolved: reopen from a newly
    /// externally validated base.
    Recovery,
}

/// A bounded staging sink for one small metadata object.
///
/// Only the manifest and the mutation-state sidecar use this path; both are
/// already bounded by caller-supplied index limits, and every individual
/// response is bounded by the caller's aggregate response ceiling through the
/// shared transfer budget.
#[derive(Default)]
struct VecStage {
    bytes: Mutex<Vec<u8>>,
}

impl VecStage {
    fn into_bytes(self) -> Vec<u8> {
        self.bytes
            .into_inner()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl StagedWriter for VecStage {
    fn write_at(
        &self,
        offset: u64,
        bytes: Vec<u8>,
    ) -> impl std::future::Future<Output = Result<(), StorageError>> + Send {
        let outcome = (|| {
            let start = usize::try_from(offset).map_err(|_| {
                StorageError::io(
                    StorageOp::CacheFill,
                    std::io::Error::other("metadata stage offset overflow"),
                )
            })?;
            let end = start.checked_add(bytes.len()).ok_or_else(|| {
                StorageError::io(
                    StorageOp::CacheFill,
                    std::io::Error::other("metadata stage extent overflow"),
                )
            })?;
            let mut guard = self
                .bytes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if guard.len() < end {
                guard.resize(end, 0);
            }
            guard[start..end].copy_from_slice(&bytes);
            Ok(())
        })();
        std::future::ready(outcome)
    }
}

/// Fetch one bounded metadata object through the shared transfer path.
///
/// Whole responses never exceed the caller's aggregate response ceiling. A
/// larger bounded metadata object is only fetched when range reads are
/// supported; otherwise it is rejected before any network transfer.
async fn fetch_metadata_object<S: ObjectStore>(
    store: &S,
    physical: &ObjectKey,
    logical: &StorageKey,
    descriptor: ContentDescriptor,
    max: u64,
    config: &RemoteTransferConfig,
    budget: &TransferBudget,
) -> IndexResult<Vec<u8>> {
    if descriptor.length > max {
        return Err(IndexError::ResourceLimit {
            limit: max,
            requested: descriptor.length,
        });
    }
    if descriptor.length == 0 {
        return Err(corrupt(format!("zero-length metadata object {logical}")));
    }
    // Forcing a zero range threshold makes the shared transfer path choose the
    // ranged staging path for any object larger than one chunk, and reject an
    // over-aggregate whole GET before any request when ranges are unavailable.
    let metadata_config = config.with_range_threshold(0);
    let stage = VecStage::default();
    transfer::fetch_to_stage(
        store,
        physical,
        descriptor,
        &metadata_config,
        budget,
        logical,
        &stage,
    )
    .await?;
    let bytes = stage.into_bytes();
    if bytes.len() as u64 != descriptor.length {
        return Err(StorageError::LengthMismatch {
            key: logical.clone(),
            expected: descriptor.length,
            actual: bytes.len() as u64,
        }
        .into());
    }
    if !descriptor.matches(&bytes) {
        return Err(StorageError::IntegrityMismatch {
            key: logical.clone(),
            expected: descriptor.digest,
            actual: ContentDigest::sha256_v1(&bytes),
        }
        .into());
    }
    Ok(bytes)
}

/// Validate, verify and materialize exactly one selected remote generation.
///
/// Ordering is deliberate: the manifest is fetched and validated (identity,
/// schema, canonical dependency keys and checked aggregate admission) **before**
/// any dependency request. Segments are materialized through the existing
/// verified [`SegmentCache`] path; the mutation state is verified directly; the
/// manifest is written under the canonical local generation-only key and the
/// local `CURRENT` v1 pointer last. `Index::open_with_limits` performs the
/// actual segment, feature, schema, sidecar, replay and visibility validation
/// before this function returns.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn materialize_generation<S: ObjectStore + 'static>(
    store: &Arc<S>,
    prefix: &RemoteKeyPrefix,
    directory: &Arc<dyn Directory>,
    cache: &SegmentCache<Arc<S>, FsDirectory>,
    config: &RemoteConfig,
    limits: &IndexLimits,
    schema: &Schema,
    registry: &AnalyzerRegistry,
    budget: &TransferBudget,
    generation: u64,
    remote_manifest_key: &StorageKey,
    manifest_descriptor: ContentDescriptor,
) -> IndexResult<(Index, Vec<PinnedSegment>)> {
    support::ensure_layout(directory.as_ref())?;

    // ---- Manifest first: identity, schema, references and aggregate bounds.
    let manifest_physical = prefix.key_for(remote_manifest_key)?;
    let manifest_bytes = fetch_metadata_object(
        store.as_ref(),
        &manifest_physical,
        remote_manifest_key,
        manifest_descriptor,
        limits.max_manifest_bytes(),
        config.transfer(),
        budget,
    )
    .await?;
    let manifest = Manifest::decode(&manifest_bytes, limits.segment_limits())?;
    let expected = support::expected_codec_schema(schema, registry)?;
    if manifest.schema != expected {
        return Err(IndexError::SchemaMismatch {
            detail:
                "remote committed schema/analyzer bindings differ from the supplied schema and \
                 registry"
                    .to_owned(),
        });
    }

    let segment_limit = limits.segment_limits().accepted_segment_bytes();
    let mut segment_keys = Vec::with_capacity(manifest.segments.len());
    let mut segment_descriptors = Vec::with_capacity(manifest.segments.len());
    for reference in &manifest.segments {
        let digest = ContentDigest::from_sha256_v1_bytes(reference.content_digest);
        let expected_key = segment_key_for_hex(&digest.to_hex());
        if reference.object_key != expected_key {
            return Err(corrupt(format!(
                "segment reference is not its canonical content-addressed key: {}",
                reference.object_key
            )));
        }
        segment_keys.push(StorageKey::parse(reference.object_key.clone())?);
        segment_descriptors.push(ContentDescriptor::new(reference.content_length, digest));
    }
    let state_reference = match &manifest.mutation_state {
        Some(reference) => {
            let digest = ContentDigest::from_sha256_v1_bytes(reference.content_digest);
            let expected_key = state_key_for_hex(&digest.to_hex());
            if reference.object_key != expected_key {
                return Err(corrupt(format!(
                    "mutation-state reference is not its canonical content-addressed key: {}",
                    reference.object_key
                )));
            }
            Some((
                StorageKey::parse(reference.object_key.clone())?,
                ContentDescriptor::new(reference.content_length, digest),
            ))
        }
        None => None,
    };

    // Checked aggregate admission before any dependency fetch.
    let declared_total = support::bounded_segment_total(
        segment_descriptors
            .iter()
            .map(|descriptor| descriptor.length),
        segment_limit,
        limits.max_snapshot_bytes(),
    )?;
    let state_length = state_reference
        .as_ref()
        .map_or(0, |(_, descriptor)| descriptor.length);
    if state_length > limits.max_mutation_state_bytes() {
        return Err(IndexError::ResourceLimit {
            limit: limits.max_mutation_state_bytes(),
            requested: state_length,
        });
    }
    let max_disk = config.transfer().max_temp_disk_bytes();
    let total_materialized = declared_total
        .checked_add(manifest_descriptor.length)
        .and_then(|total| total.checked_add(state_length))
        .and_then(|total| total.checked_add(CURRENT_MAX_BYTES as u64))
        .ok_or(IndexError::ResourceLimit {
            limit: max_disk,
            requested: u64::MAX,
        })?;
    if total_materialized > max_disk {
        return Err(IndexError::ResourceLimit {
            limit: max_disk,
            requested: total_materialized,
        });
    }
    // Pinned segment bytes must fit the cache that holds them.
    if declared_total > config.cache().max_cache_bytes {
        return Err(IndexError::ResourceLimit {
            limit: config.cache().max_cache_bytes,
            requested: declared_total,
        });
    }

    // ---- Mutation-state sidecar (bounded, verified) before segments.
    let mut state_bytes = None;
    if let Some((logical, descriptor)) = &state_reference {
        let physical = prefix.key_for(logical)?;
        let bytes = fetch_metadata_object(
            store.as_ref(),
            &physical,
            logical,
            *descriptor,
            limits.max_mutation_state_bytes(),
            config.transfer(),
            budget,
        )
        .await?;
        state_bytes = Some((logical.clone(), bytes));
    }

    // ---- Segments through the existing verified cache/transfer path.
    let mut pins = Vec::with_capacity(segment_descriptors.len());
    for (reference, (logical, descriptor)) in manifest
        .segments
        .iter()
        .zip(segment_keys.iter().zip(segment_descriptors.iter()))
    {
        let object_key = ObjectKey::parse(reference.object_key.clone())
            .map_err(|reason| StorageError::InvalidKey { reason })?;
        let segment = SegmentDescriptor::new(object_key, *descriptor);
        let destination = logical.clone();
        let fetch_physical = prefix.key_for(logical)?;
        let fetch_logical = logical.clone();
        let pin = Box::pin(cache.prepare_remote(&segment, destination, move |sink| {
            let physical = fetch_physical.clone();
            let logical = fetch_logical.clone();
            async move {
                transfer::fetch_to_stage(
                    store.as_ref(),
                    &physical,
                    *descriptor,
                    config.transfer(),
                    budget,
                    &logical,
                    &sink,
                )
                .await
            }
        }))
        .await?;
        pins.push(pin);
    }

    // ---- Local metadata last, with CURRENT v1 as the final installation.
    if let Some((logical, bytes)) = state_bytes {
        directory.atomic_write(&logical, &bytes)?;
    }
    let local_manifest_key = StorageKey::parse(manifest_key_for(generation))?;
    directory.atomic_write(&local_manifest_key, &manifest_bytes)?;
    let pointer = CurrentPointer::new(
        generation,
        manifest_descriptor.length,
        manifest_descriptor.digest,
    )?;
    let current_key = StorageKey::parse(CURRENT_KEY)?;
    directory.atomic_write(&current_key, &pointer.encode()?)?;

    // The existing local opener performs the real segment, feature, schema,
    // sidecar, replay and visibility validation.
    let index = Index::open_with_limits(
        Arc::clone(directory),
        schema.clone(),
        registry.clone(),
        limits.clone(),
    )?;
    Ok((index, pins))
}

/// An exclusively created, privately owned disposable workspace directory.
///
/// The guard owns the exact child directory returned by its successful
/// exclusive `create_dir`. Dropping it attempts to remove only that child, so a
/// caller error, a dropped future and an ordinary handle drop all release the
/// workspace without ever touching the shared root or a pre-existing path.
///
/// The process-crash and operating-system-refusal cases are outside what a Rust
/// `Drop` guarantee can cover; the attempt is still made exactly once.
struct OwnedWorkspace {
    path: PathBuf,
}

impl OwnedWorkspace {
    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for OwnedWorkspace {
    fn drop(&mut self) {
        // Only the exact owned child is removed; the shared root and any
        // pre-existing/colliding directory are never guessed or deleted.
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Create an exclusively owned disposable workspace directory.
///
/// A pre-existing directory is never reused or deleted: creation is exclusive
/// and a name collision advances the process-local sequence. The returned guard
/// is installed immediately after the exclusive creation succeeds, with no
/// fallible operation or await in between.
fn create_exclusive_workspace(root: &Path, label: &str) -> IndexResult<OwnedWorkspace> {
    std::fs::create_dir_all(root)
        .map_err(|error| IndexError::Storage(StorageError::io(StorageOp::CreateDir, error)))?;
    for _ in 0..64 {
        let id = WRITER_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = root.join(format!("{label}-{}-{id}", std::process::id()));
        match std::fs::create_dir(&path) {
            Ok(()) => return Ok(OwnedWorkspace { path }),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(IndexError::Storage(StorageError::io(
                    StorageOp::CreateDir,
                    error,
                )));
            }
        }
    }
    Err(invalid(
        "could not create an exclusive external publication workspace",
    ))
}

/// A cluster-neutral writer that prepares immutable data for an external
/// Publication Authority.
///
/// The writer uses the existing local single-writer lifecycle and immutable
/// codecs in a private, exclusively created workspace. It never writes a remote
/// `index/CURRENT`, never mutates authority state, never deletes or lists remote
/// objects and never discovers a base by inference.
pub struct ExternalPublicationWriter<S: ObjectStore + 'static> {
    store: Arc<S>,
    config: RemoteConfig,
    limits: IndexLimits,
    schema: Schema,
    registry: AnalyzerRegistry,
    writer: IndexWriter,
    confirmed: RemoteBaseGeneration,
    lifecycle: LifecycleState,
    // Declared last so every dependent local handle is dropped before the
    // owned workspace is removed.
    workspace: OwnedWorkspace,
}

impl<S: ObjectStore + 'static> ExternalPublicationWriter<S> {
    /// Open an external writer from an explicit caller-supplied base.
    ///
    /// `Empty` creates a fresh private local index without any remote read.
    /// `Committed(selected)` hydrates and validates exactly that generation.
    /// A missing authority pointer must be resolved by the caller before
    /// selecting a base; this method never infers `Empty`.
    pub async fn open_from_base(
        store: Arc<S>,
        config: RemoteConfig,
        schema: Schema,
        registry: AnalyzerRegistry,
        limits: IndexLimits,
        base: RemoteBaseGeneration,
    ) -> IndexResult<Self> {
        config.validate()?;
        // Declared before every dependent local handle: on error, ordinary drop
        // or cancellation those handles are dropped first and this owned guard
        // removes only the child it created.
        let workspace = create_exclusive_workspace(config.workspace_root(), "external-writer")?;
        let directory: Arc<dyn Directory> = Arc::new(FsDirectory::open(workspace.path())?);
        let confirmed = base.clone();
        let writer = match base {
            RemoteBaseGeneration::Empty => {
                let index = Index::create_with_limits(
                    Arc::clone(&directory),
                    schema.clone(),
                    registry.clone(),
                    limits.clone(),
                )?;
                index.writer()?
            }
            RemoteBaseGeneration::Committed(selected) => {
                let cache = SegmentCache::new(
                    Arc::clone(&store),
                    FsDirectory::open(workspace.path())?,
                    cache_config(&config),
                );
                let budget = TransferBudget::new(config.transfer(), transfer::default_sleeper());
                let manifest_key = selected.manifest_key()?;
                let (index, _pins) = materialize_generation(
                    &store,
                    config.prefix(),
                    &directory,
                    &cache,
                    &config,
                    &limits,
                    &schema,
                    &registry,
                    &budget,
                    selected.generation(),
                    &manifest_key,
                    selected.manifest(),
                )
                .await?;
                index.writer()?
            }
        };
        Ok(Self {
            store,
            config,
            limits,
            schema,
            registry,
            writer,
            confirmed,
            lifecycle: LifecycleState::Usable,
            workspace,
        })
    }

    /// Admit one insert-only document.
    pub fn insert(&mut self, document: Document) -> IndexResult<()> {
        self.ensure_usable()?;
        self.writer.insert(document)
    }

    /// Apply a typed mutation request.
    pub fn apply(&mut self, request: MutationRequest) -> IndexResult<MutationResponse> {
        self.ensure_usable()?;
        self.writer.apply(request)
    }

    /// Apply an ordered, atomic mutation batch.
    pub fn apply_batch(
        &mut self,
        batch: &MutationBatch,
        cancel: &dyn crate::analysis::Cancellation,
    ) -> IndexResult<MutationBatchResponse> {
        self.ensure_usable()?;
        self.writer.apply_batch(batch, cancel)
    }

    /// Atomically tombstone every live key selected by `selector`.
    pub fn delete_by_query(
        &mut self,
        selector: QueryMutationSelector,
        cancel: &dyn crate::analysis::Cancellation,
    ) -> IndexResult<MutationBatchResponse> {
        self.ensure_usable()?;
        self.writer.delete_by_query(selector, cancel)
    }

    /// Atomically patch every live key selected by `selector`.
    pub fn update_by_query(
        &mut self,
        selector: QueryMutationSelector,
        patch: DocumentPatch,
        cancel: &dyn crate::analysis::Cancellation,
    ) -> IndexResult<MutationBatchResponse> {
        self.ensure_usable()?;
        self.writer.update_by_query(selector, patch, cancel)
    }

    /// Atomically replace every live key selected by `selector` with a template.
    pub fn replace_by_query(
        &mut self,
        selector: QueryMutationSelector,
        replacement: Document,
        cancel: &dyn crate::analysis::Cancellation,
    ) -> IndexResult<MutationBatchResponse> {
        self.ensure_usable()?;
        self.writer.replace_by_query(selector, replacement, cancel)
    }

    /// Atomically upsert at most one query match, with an explicit fallback.
    pub fn upsert_by_query(
        &mut self,
        selector: QueryMutationSelector,
        replacement: Document,
        fallback: Document,
        cancel: &dyn crate::analysis::Cancellation,
    ) -> IndexResult<MutationBatchResponse> {
        self.ensure_usable()?;
        self.writer
            .upsert_by_query(selector, replacement, fallback, cancel)
    }

    /// Build the pending batch into one immutable segment without publishing it.
    pub fn flush(&mut self) -> IndexResult<FlushOutcome> {
        self.ensure_usable()?;
        self.writer.flush()
    }

    /// Publish a new volatile immutable reader view.
    pub fn refresh(&mut self) -> IndexResult<Arc<ReaderSnapshot>> {
        self.ensure_usable()?;
        self.writer.refresh()
    }

    /// The latest reader view, or a pending/recovery rejection.
    pub fn reader(&self) -> IndexResult<Arc<ReaderSnapshot>> {
        self.ensure_usable()?;
        Ok(self.writer.reader())
    }

    /// Pin the latest reader view, or a pending/recovery rejection.
    pub fn pin(&self) -> IndexResult<PitHandle> {
        self.ensure_usable()?;
        self.writer.pin()
    }

    /// The exact base the caller confirmed so far, never an advanced local
    /// candidate.
    #[must_use]
    pub const fn confirmed_base(&self) -> &RemoteBaseGeneration {
        &self.confirmed
    }

    /// Locally commit all accepted mutations and upload the resulting immutable
    /// objects, returning at most one candidate for external publication.
    ///
    /// No-op bases perform no local commit, no object write and no remote
    /// request. Once the local commit advances, the writer is synchronously
    /// marked recovery-required **before the first await**, so a dropped future
    /// can never leave a reusable advanced local writer.
    pub async fn prepare_commit(&mut self) -> IndexResult<PreparationOutcome> {
        self.ensure_usable()?;
        if self.writer.pending_mutations() == 0
            && self.writer.pending_documents() == 0
            && self.writer.flushed_segments() == 0
        {
            return Ok(PreparationOutcome::NoChange);
        }
        // The successor generation is derived from the confirmed base, never
        // from an unvalidated local counter.
        let expected = match &self.confirmed {
            RemoteBaseGeneration::Empty => Ok(1),
            RemoteBaseGeneration::Committed(selected) => selected.successor_generation(),
        };
        let expected = match expected {
            Ok(expected) => expected,
            Err(error) => {
                self.lifecycle = LifecycleState::Recovery;
                return Err(error);
            }
        };
        let outcome = match self.writer.commit() {
            Ok(outcome) => outcome,
            Err(error) => {
                self.lifecycle = LifecycleState::Recovery;
                return Err(error);
            }
        };
        if outcome.no_op {
            return Ok(PreparationOutcome::NoChange);
        }
        self.lifecycle = LifecycleState::Recovery;
        let prepared = self.upload_committed_candidate(expected).await?;
        // A returned candidate is never trusted on upload acknowledgment alone:
        // the exact uploaded manifest, sidecar and segments are independently
        // read back through the existing bounded materialization path. Any
        // failure or cancellation leaves the writer in `Recovery`.
        verify_remote_generation(
            Arc::clone(&self.store),
            self.config.clone(),
            self.schema.clone(),
            self.registry.clone(),
            self.limits.clone(),
            prepared.candidate().clone(),
        )
        .await?;
        self.lifecycle = LifecycleState::AwaitingPublication(prepared.clone());
        Ok(PreparationOutcome::Prepared(prepared))
    }

    /// Confirm that the exact pending candidate was published authoritatively.
    ///
    /// This is a local lifecycle transition, not evidence of remote durability
    /// and not continued distributed write admission: the caller must establish
    /// both outside core before relying on it. Only an exact base+candidate match
    /// resumes local use; anything else poisons the writer.
    pub fn confirm_publication(&mut self, prepared: &PreparedGeneration) -> IndexResult<()> {
        match &self.lifecycle {
            LifecycleState::Recovery => Err(recovery_error()),
            LifecycleState::AwaitingPublication(pending) if pending == prepared => {
                self.confirmed = RemoteBaseGeneration::Committed(prepared.candidate.clone());
                self.lifecycle = LifecycleState::Usable;
                Ok(())
            }
            _ => {
                self.lifecycle = LifecycleState::Recovery;
                Err(IndexError::RemoteConflict {
                    detail: "confirmation does not match the single pending prepared candidate"
                        .to_owned(),
                })
            }
        }
    }

    /// Release the local writer lock in every state and discard the private
    /// workspace.
    ///
    /// An unconfirmed or rejected candidate is never resumed: the caller must
    /// reopen from a newly externally validated base.
    pub fn close(self) -> IndexResult<()> {
        let Self {
            writer, workspace, ..
        } = self;
        // `IndexWriter::close` consumes and releases the lock; the owned guard
        // is dropped afterwards even when lock release returns an error.
        let released = writer.close();
        drop(workspace);
        released
    }

    fn ensure_usable(&self) -> IndexResult<()> {
        match &self.lifecycle {
            LifecycleState::Usable => Ok(()),
            LifecycleState::AwaitingPublication(_) => Err(IndexError::PublicationPending),
            LifecycleState::Recovery => Err(recovery_error()),
        }
    }

    /// Collect, preflight and upload the just-committed local generation.
    async fn upload_committed_candidate(
        &mut self,
        expected_generation: u64,
    ) -> IndexResult<PreparedGeneration> {
        let (generation, manifest_length, manifest_digest) = {
            let directory = self.writer.directory();
            let current_key = StorageKey::parse(CURRENT_KEY)?;
            let bytes =
                support::read_bounded(directory.as_ref(), &current_key, CURRENT_MAX_BYTES as u64)?;
            let pointer = CurrentPointer::parse(&bytes)?;
            (
                pointer.generation(),
                pointer.manifest_length(),
                pointer.manifest_digest(),
            )
        };
        let candidate = RemoteGeneration::new(
            generation,
            ContentDescriptor::new(manifest_length, manifest_digest),
        )?;
        if candidate.generation() != expected_generation {
            return Err(corrupt(format!(
                "local committed generation {} does not succeed the confirmed base",
                candidate.generation()
            )));
        }
        let manifest_key = candidate.manifest_key()?;
        let directory = self.writer.directory().clone();
        let inventory = publication::collect_external_candidate(
            directory.as_ref(),
            &self.limits,
            &self.schema,
            &self.registry,
            generation,
            manifest_key,
            candidate.manifest(),
        )?;
        publication::upload_candidate(
            self.store.as_ref(),
            self.config.prefix(),
            directory.as_ref(),
            &inventory,
        )
        .await?;
        Ok(PreparedGeneration {
            base: self.confirmed.clone(),
            candidate,
        })
    }
}

impl<S: ObjectStore> std::fmt::Debug for ExternalPublicationWriter<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let lifecycle = match &self.lifecycle {
            LifecycleState::Usable => "usable",
            LifecycleState::AwaitingPublication(_) => "awaiting-publication",
            LifecycleState::Recovery => "recovery-required",
        };
        f.debug_struct("ExternalPublicationWriter")
            .field("confirmed", &self.confirmed)
            .field("lifecycle", &lifecycle)
            .finish_non_exhaustive()
    }
}

/// A read-only materialized view of exactly one caller-selected remote
/// generation.
///
/// The reader exposes no writer. It never chooses another generation and never
/// uploads the local `CURRENT`.
pub struct ExternalGenerationReader<S: ObjectStore + 'static> {
    _store: Arc<S>,
    index: Index,
    _pins: Vec<PinnedSegment>,
    _cache: SegmentCache<Arc<S>, FsDirectory>,
    stats: Arc<TransferStats>,
    selected: RemoteGeneration,
    // Declared last so the index, pins and cache release their handles before
    // the owned workspace is removed.
    _workspace: OwnedWorkspace,
}

impl<S: ObjectStore + 'static> ExternalGenerationReader<S> {
    /// Verify and materialize exactly `selected` into a private workspace.
    pub async fn open_exact(
        store: Arc<S>,
        config: RemoteConfig,
        schema: Schema,
        registry: AnalyzerRegistry,
        limits: IndexLimits,
        selected: RemoteGeneration,
    ) -> IndexResult<Self> {
        config.validate()?;
        // Declared before every dependent local handle so error and
        // cancellation paths drop them first and then remove only this child.
        let workspace = create_exclusive_workspace(config.workspace_root(), "external-reader")?;
        let directory: Arc<dyn Directory> = Arc::new(FsDirectory::open(workspace.path())?);
        let cache = SegmentCache::new(
            Arc::clone(&store),
            FsDirectory::open(workspace.path())?,
            cache_config(&config),
        );
        let budget = TransferBudget::new(config.transfer(), transfer::default_sleeper());
        let stats = budget.stats();
        let manifest_key = selected.manifest_key()?;
        let (index, pins) = materialize_generation(
            &store,
            config.prefix(),
            &directory,
            &cache,
            &config,
            &limits,
            &schema,
            &registry,
            &budget,
            selected.generation(),
            &manifest_key,
            selected.manifest(),
        )
        .await?;
        Ok(Self {
            _store: store,
            index,
            _pins: pins,
            _cache: cache,
            stats,
            selected,
            _workspace: workspace,
        })
    }

    /// An immutable snapshot of the verified selected generation.
    #[must_use]
    pub fn snapshot(&self) -> Arc<ReaderSnapshot> {
        self.index.snapshot()
    }

    /// Pin the verified selected generation as a point-in-time handle.
    pub fn pin(&self) -> IndexResult<PitHandle> {
        self.index.pin()
    }

    /// The selected generation.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.selected.generation()
    }

    /// The selected generation identity (generation plus manifest descriptor).
    #[must_use]
    pub const fn selected(&self) -> &RemoteGeneration {
        &self.selected
    }

    /// The transfer counters for this materialization.
    #[must_use]
    pub fn transfer_stats(&self) -> Arc<TransferStats> {
        Arc::clone(&self.stats)
    }
}

impl<S: ObjectStore> std::fmt::Debug for ExternalGenerationReader<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExternalGenerationReader")
            .field("selected", &self.selected)
            .finish_non_exhaustive()
    }
}

/// Independently verify that exactly `selected` is materializable from the
/// authoritative store.
///
/// This is a read-only remote operation: it performs no remote write, no
/// deletion, no listing and no pointer transition. Local files are disposable
/// and removed after verification.
pub async fn verify_remote_generation<S: ObjectStore + 'static>(
    store: Arc<S>,
    config: RemoteConfig,
    schema: Schema,
    registry: AnalyzerRegistry,
    limits: IndexLimits,
    selected: RemoteGeneration,
) -> IndexResult<()> {
    config.validate()?;
    // Declared before every dependent local handle: a verification error or a
    // dropped future drops the index/pins/cache and then only this child.
    let workspace = create_exclusive_workspace(config.workspace_root(), "external-verify")?;
    let directory: Arc<dyn Directory> = Arc::new(FsDirectory::open(workspace.path())?);
    let cache = SegmentCache::new(
        Arc::clone(&store),
        FsDirectory::open(workspace.path())?,
        cache_config(&config),
    );
    let budget = TransferBudget::new(config.transfer(), transfer::default_sleeper());
    let manifest_key = selected.manifest_key()?;
    let (index, pins) = materialize_generation(
        &store,
        config.prefix(),
        &directory,
        &cache,
        &config,
        &limits,
        &schema,
        &registry,
        &budget,
        selected.generation(),
        &manifest_key,
        selected.manifest(),
    )
    .await?;
    drop(pins);
    drop(index);
    drop(cache);
    drop(directory);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_generation_validates_identity() {
        let digest = ContentDigest::sha256_v1(b"manifest");
        assert!(RemoteGeneration::new(0, ContentDescriptor::new(1, digest)).is_err());
        assert!(RemoteGeneration::new(1, ContentDescriptor::new(0, digest)).is_err());
        let selected = RemoteGeneration::new(7, ContentDescriptor::new(9, digest)).unwrap();
        assert_eq!(selected.generation(), 7);
        assert_eq!(selected.manifest().length, 9);
        assert_eq!(
            selected.manifest_key().unwrap().as_str(),
            format!(
                "index/manifests/g-0000000000000007-{}.manifest",
                digest.to_hex()
            )
        );
        assert_eq!(selected.successor_generation().unwrap(), 8);
        let last = RemoteGeneration::new(u64::MAX, ContentDescriptor::new(1, digest)).unwrap();
        assert!(matches!(
            last.successor_generation(),
            Err(IndexError::GenerationOverflow)
        ));
    }

    #[test]
    fn external_manifest_key_binds_generation_and_digest() {
        let digest = ContentDigest::sha256_v1(b"one");
        let other = ContentDigest::sha256_v1(b"two");
        assert_eq!(
            external_manifest_key(1, digest),
            "index/manifests/g-0000000000000001-".to_owned() + &digest.to_hex() + ".manifest"
        );
        assert_ne!(
            external_manifest_key(1, digest),
            external_manifest_key(1, other)
        );
    }

    #[test]
    fn vec_stage_writes_ranges_at_offsets() {
        let stage = VecStage::default();
        futures::executor::block_on(StagedWriter::write_at(&stage, 4, vec![1, 2])).unwrap();
        futures::executor::block_on(StagedWriter::write_at(&stage, 0, vec![9])).unwrap();
        assert_eq!(stage.into_bytes(), vec![9, 0, 0, 0, 1, 2]);
    }
}
