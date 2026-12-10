//! Ordered remote publication of one committed generation (PR 13, D04-F).
//!
//! Two callers share this module:
//!
//! * the standalone [`super::RemoteIndexWriter`], whose durability boundary is
//!   the provider-enforced CAS of the remote `index/CURRENT`; and
//! * the cluster-neutral [`super::ExternalPublicationWriter`], which only
//!   uploads immutable create-if-absent data and never writes a remote pointer.
//!
//! The standalone remote commit state machine is:
//!
//! ```text
//! CLEAN(remote base or ABSENT)
//!  -> LOCAL_COMMITTED(candidate)
//!  -> UPLOAD_IMMUTABLE_SEGMENTS
//!  -> UPLOAD_MUTATION_STATE
//!  -> UPLOAD_IMMUTABLE_MANIFEST
//!  -> VERIFY_ALL_REFERENCES
//!  -> CAS_REMOTE_CURRENT   (last, provider-enforced)
//!       -> PUBLISHED | CONFLICT | RECOVERY_REQUIRED
//! ```
//!
//! Every immutable object is content-addressed and uploaded with
//! create-if-absent so an existing byte-identical object is idempotent and a
//! different object under the same key is a typed conflict that is never
//! overwritten. Segment and sidecar bytes are **not** collected into one
//! inventory: each object is read from the locked local workspace and verified
//! immediately before its own upload, so preparation stays bounded by one
//! object at a time plus the bounded manifest bytes.
//!
//! No orphan remote object is ever deleted on failure; online remote garbage
//! collection is deferred.

use quervant_objectstore::{
    ContentDescriptor, ContentDigest, ObjectStore, ObjectStoreError, PutOutcome, PutPrecondition,
    TransferLimits,
};

use crate::analysis::AnalyzerRegistry;
use crate::contract::schema::Schema;
use crate::index::support;
use crate::index::{
    CURRENT_KEY, CURRENT_MAX_BYTES, CurrentPointer, IndexError, IndexLimits, IndexResult,
    segment_key_for_hex, state_key_for_hex,
};
use crate::segment::{CodecSchema, Manifest};
use crate::storage::{Directory, StorageError, StorageKey};

use super::config::{RemoteConfig, RemoteKeyPrefix};

/// The authoritative remote base a standalone writer last observed.
#[derive(Debug, Clone)]
pub(crate) struct RemoteBase {
    /// Raw bytes of the base `CURRENT`, absent on a first commit.
    pub(crate) current_bytes: Option<Vec<u8>>,
}

impl RemoteBase {
    /// The digest of the base `CURRENT` bytes, if any.
    #[must_use]
    pub(crate) fn digest(&self) -> Option<ContentDigest> {
        self.current_bytes
            .as_ref()
            .map(|bytes| ContentDigest::sha256_v1(bytes))
    }
}

/// One immutable object to publish, described but not retained.
///
/// The bytes are re-read from the locked local workspace immediately before the
/// corresponding upload; only the declared identity and the local admission
/// bound are carried here.
#[derive(Debug, Clone)]
pub(crate) struct CandidateObject {
    /// Logical (unprefixed) key.
    pub(crate) logical_key: StorageKey,
    /// Exact content identity.
    pub(crate) descriptor: ContentDescriptor,
    /// Local per-object admission bound used by `read_verified`.
    pub(crate) max_bytes: u64,
}

/// The locally committed generation to publish.
///
/// Segments and mutation state are described only; at most the bounded manifest
/// bytes are retained.
#[derive(Debug)]
pub(crate) struct Candidate {
    /// Candidate generation.
    pub(crate) generation: u64,
    /// Manifest logical key: generation-only for standalone, generation plus
    /// digest for external preparation.
    pub(crate) manifest_key: StorageKey,
    /// Manifest descriptor.
    pub(crate) manifest_descriptor: ContentDescriptor,
    /// Verified manifest bytes (bounded by `max_manifest_bytes`).
    pub(crate) manifest_bytes: Vec<u8>,
    /// Segments and mutation state, in upload order.
    pub(crate) immutables: Vec<CandidateObject>,
}

fn corrupt(detail: String) -> IndexError {
    IndexError::CorruptCommittedState { detail }
}

fn canonical_digest(digest: [u8; 32]) -> (String, ContentDigest) {
    let digest = ContentDigest::from_sha256_v1_bytes(digest);
    (digest.to_hex(), digest)
}

/// The complete decoded materialization budget for one generation.
///
/// This is the admission rule shared by external preparation and remote
/// materialization. Every bound is checked against already-decoded values and no
/// bulk bytes are retained or returned.
///
/// Precedence is fixed and matches the historical read-back order: per-segment
/// and aggregate snapshot bounds, the mutation-state sidecar bound, the checked
/// temporary-disk total (segments plus manifest plus sidecar plus the local
/// `CURRENT` size, refusing `u64` overflow), and finally the pinned-segment
/// cache capacity.
///
/// This helper does **not** cover every read-back limit: the cache's per-object
/// response ceiling and the capability-dependent no-range whole-object ceiling
/// are transfer-path limits, so external preparation enforces them separately
/// through [`validate_external_read_back_limits`] before the first PUT.
pub(crate) fn validate_materialization_budget(
    manifest: &Manifest,
    manifest_length: u64,
    limits: &IndexLimits,
    config: &RemoteConfig,
) -> IndexResult<()> {
    let declared_total = support::bounded_segment_total(
        manifest
            .segments
            .iter()
            .map(|reference| reference.content_length),
        limits.segment_limits().accepted_segment_bytes(),
        limits.max_snapshot_bytes(),
    )?;
    let state_length = manifest
        .mutation_state
        .as_ref()
        .map_or(0, |reference| reference.content_length);
    if state_length > limits.max_mutation_state_bytes() {
        return Err(IndexError::ResourceLimit {
            limit: limits.max_mutation_state_bytes(),
            requested: state_length,
        });
    }
    let max_disk = config.transfer().max_temp_disk_bytes();
    let total_materialized = declared_total
        .checked_add(manifest_length)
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
    if declared_total > config.cache().max_cache_bytes {
        return Err(IndexError::ResourceLimit {
            limit: config.cache().max_cache_bytes,
            requested: declared_total,
        });
    }
    Ok(())
}

/// External-only preparation admission context.
///
/// `range_read` is the store's advertised local capability observation, taken
/// before any request. It is not discovered by a GET or HEAD probe.
struct ExternalPreflight<'a> {
    schema: &'a CodecSchema,
    config: &'a RemoteConfig,
    range_read: bool,
}

/// Enforce the read-back transfer limits that the shared decoded budget cannot
/// express, before the first external PUT.
///
/// The verified segment cache rejects a segment longer than
/// `cache.max_response_bytes`. Without range reads, the transfer path also
/// rejects any whole-object GET longer than the aggregate response ceiling, so
/// the manifest, the optional mutation-state sidecar and every segment must each
/// fit that ceiling individually. Comparisons are inclusive at equality and are
/// per object, never a sum of objects. With range reads advertised, large
/// objects are transferred in bounded chunks and only the cache ceiling applies.
fn validate_external_read_back_limits(
    manifest: &Manifest,
    manifest_length: u64,
    config: &RemoteConfig,
    range_read: bool,
) -> IndexResult<()> {
    let response_limit = config.cache().max_response_bytes;
    for reference in &manifest.segments {
        if reference.content_length > response_limit {
            return Err(IndexError::ResourceLimit {
                limit: response_limit,
                requested: reference.content_length,
            });
        }
    }
    if range_read {
        return Ok(());
    }
    let aggregate_limit = config.transfer().max_aggregate_response_bytes();
    if manifest_length > aggregate_limit {
        return Err(IndexError::ResourceLimit {
            limit: aggregate_limit,
            requested: manifest_length,
        });
    }
    if let Some(reference) = &manifest.mutation_state
        && reference.content_length > aggregate_limit
    {
        return Err(IndexError::ResourceLimit {
            limit: aggregate_limit,
            requested: reference.content_length,
        });
    }
    for reference in &manifest.segments {
        if reference.content_length > aggregate_limit {
            return Err(IndexError::ResourceLimit {
                limit: aggregate_limit,
                requested: reference.content_length,
            });
        }
    }
    Ok(())
}

/// Capture the complete candidate inventory and validate it before any upload.
///
/// The decoded manifest drives the inventory, so a malformed or unsupported
/// manifest is rejected before any object is written. When the external
/// preflight context is supplied (external preparation) the manifest must bind
/// exactly that codec schema and must pass both the shared decoded materialization
/// budget and the external read-back transfer limits before the candidate is
/// returned. Standalone collection keeps only its historical aggregate
/// segment-total admission and never acquires external publication rules.
fn preflight_candidate(
    directory: &dyn Directory,
    limits: &IndexLimits,
    generation: u64,
    local_manifest_key: &StorageKey,
    manifest_descriptor: ContentDescriptor,
    remote_manifest_key: Option<StorageKey>,
    external: Option<ExternalPreflight<'_>>,
) -> IndexResult<Candidate> {
    let manifest_bytes = support::read_verified(
        directory,
        local_manifest_key,
        manifest_descriptor,
        limits.max_manifest_bytes(),
    )?;
    let manifest = Manifest::decode(&manifest_bytes, limits.segment_limits())?;
    if let Some(external) = &external
        && manifest.schema != *external.schema
    {
        return Err(IndexError::SchemaMismatch {
            detail: "committed schema/analyzer bindings differ from the supplied schema and \
                     registry"
                .to_owned(),
        });
    }

    let segment_limit = limits.segment_limits().accepted_segment_bytes();
    let mut immutables = Vec::with_capacity(manifest.segments.len() + 1);
    for reference in &manifest.segments {
        let (hex, digest) = canonical_digest(reference.content_digest);
        let expected_key = segment_key_for_hex(&hex);
        if reference.object_key != expected_key {
            return Err(corrupt(format!(
                "segment reference is not its canonical content-addressed key: {}",
                reference.object_key
            )));
        }
        immutables.push(CandidateObject {
            logical_key: StorageKey::parse(reference.object_key.clone())?,
            descriptor: ContentDescriptor::new(reference.content_length, digest),
            max_bytes: segment_limit,
        });
    }
    if let Some(reference) = &manifest.mutation_state {
        let (hex, digest) = canonical_digest(reference.content_digest);
        let expected_key = state_key_for_hex(&hex);
        if reference.object_key != expected_key {
            return Err(corrupt(format!(
                "mutation-state reference is not its canonical content-addressed key: {}",
                reference.object_key
            )));
        }
        immutables.push(CandidateObject {
            logical_key: StorageKey::parse(reference.object_key.clone())?,
            descriptor: ContentDescriptor::new(reference.content_length, digest),
            max_bytes: limits.max_mutation_state_bytes(),
        });
    }

    // Admission before any upload: external preparation applies the complete
    // shared materialization budget (segment/snapshot/sidecar/temporary-disk
    // and cache capacity) plus the transfer limits its mandatory read-back will
    // enforce, so an over-budget candidate can never leave immutable remote
    // objects; standalone collection keeps its historical aggregate
    // segment-total check.
    match &external {
        Some(external) => {
            validate_materialization_budget(
                &manifest,
                manifest_descriptor.length,
                limits,
                external.config,
            )?;
            validate_external_read_back_limits(
                &manifest,
                manifest_descriptor.length,
                external.config,
                external.range_read,
            )?;
        }
        None => {
            let _declared_total = support::bounded_segment_total(
                manifest
                    .segments
                    .iter()
                    .map(|reference| reference.content_length),
                segment_limit,
                limits.max_snapshot_bytes(),
            )?;
        }
    }

    Ok(Candidate {
        generation,
        manifest_key: remote_manifest_key.unwrap_or_else(|| local_manifest_key.clone()),
        manifest_descriptor,
        manifest_bytes,
        immutables,
    })
}

/// Collect the verified standalone candidate generation from the local writer
/// workspace (generation-only manifest addressing, no schema re-binding).
pub(crate) fn collect_candidate(
    directory: &dyn Directory,
    pointer: &CurrentPointer,
    limits: &IndexLimits,
) -> IndexResult<Candidate> {
    preflight_candidate(
        directory,
        limits,
        pointer.generation(),
        pointer.manifest_key(),
        ContentDescriptor::new(pointer.manifest_length(), pointer.manifest_digest()),
        None,
        None,
    )
}

/// Collect a candidate for externally authorized publication.
///
/// The manifest is addressed by generation plus digest, the manifest must bind
/// exactly the supplied schema/analyzer registry, and the candidate must pass
/// the complete materialization budget plus the capability-dependent read-back
/// transfer limits before the caller uploads anything.
#[allow(clippy::too_many_arguments)]
pub(crate) fn collect_external_candidate(
    directory: &dyn Directory,
    limits: &IndexLimits,
    config: &RemoteConfig,
    schema: &Schema,
    registry: &AnalyzerRegistry,
    generation: u64,
    remote_manifest_key: StorageKey,
    manifest_descriptor: ContentDescriptor,
    range_read: bool,
) -> IndexResult<Candidate> {
    let expected = support::expected_codec_schema(schema, registry)?;
    // The locked local workspace holds the manifest under its canonical
    // generation-only name; only the remote object uses the generation-plus-
    // digest name.
    let local_manifest_key = StorageKey::parse(crate::index::manifest_key_for(generation))?;
    preflight_candidate(
        directory,
        limits,
        generation,
        &local_manifest_key,
        manifest_descriptor,
        Some(remote_manifest_key),
        Some(ExternalPreflight {
            schema: &expected,
            config,
            range_read,
        }),
    )
}

fn conflict(detail: impl Into<String>) -> IndexError {
    IndexError::RemoteConflict {
        detail: detail.into(),
    }
}

/// Upload one generation's immutable objects, then its manifest.
///
/// Segments and mutation state precede the manifest. Each object is read from
/// the locked local workspace, length/digest verified, and written with
/// create-if-absent immediately afterwards, so preparation never retains a
/// whole generation in memory.
pub(crate) async fn upload_candidate<S: ObjectStore>(
    store: &S,
    prefix: &RemoteKeyPrefix,
    directory: &dyn Directory,
    candidate: &Candidate,
) -> IndexResult<()> {
    for object in &candidate.immutables {
        let bytes = support::read_verified(
            directory,
            &object.logical_key,
            object.descriptor,
            object.max_bytes,
        )?;
        put_immutable(
            store,
            prefix,
            &object.logical_key,
            &object.descriptor,
            &bytes,
        )
        .await?;
    }
    put_immutable(
        store,
        prefix,
        &candidate.manifest_key,
        &candidate.manifest_descriptor,
        &candidate.manifest_bytes,
    )
    .await
}

async fn put_immutable<S: ObjectStore>(
    store: &S,
    prefix: &RemoteKeyPrefix,
    logical_key: &StorageKey,
    descriptor: &ContentDescriptor,
    bytes: &[u8],
) -> IndexResult<()> {
    let physical = prefix.key_for(logical_key)?;
    let limits = TransferLimits::new(descriptor.length.max(1));
    match store
        .put(
            &physical,
            descriptor,
            bytes,
            PutPrecondition::IfAbsent,
            &limits,
        )
        .await
    {
        // `AlreadyPresent` is success only under the ObjectStore exact-content
        // contract: an existing byte-identical object. A different object is a
        // typed `Conflict` and is never overwritten.
        Ok(PutOutcome::Created | PutOutcome::AlreadyPresent) => Ok(()),
        Ok(_) => Ok(()),
        Err(ObjectStoreError::Conflict { .. }) => Err(conflict(format!(
            "immutable object already exists with different bytes: {}",
            logical_key.as_str()
        ))),
        Err(error) => Err(IndexError::Storage(map_object_error(error, logical_key))),
    }
}

/// Verify that every uploaded object is present with its declared identity.
///
/// Standalone publication keeps this read-back verification before the pointer
/// transition. The objects were just uploaded by this writer, so the bounded
/// `head` probe observes only bytes this process already admitted.
async fn verify_references<S: ObjectStore>(
    store: &S,
    prefix: &RemoteKeyPrefix,
    candidate: &Candidate,
) -> IndexResult<()> {
    let mut objects: Vec<(&StorageKey, &ContentDescriptor)> = candidate
        .immutables
        .iter()
        .map(|object| (&object.logical_key, &object.descriptor))
        .collect();
    objects.push((&candidate.manifest_key, &candidate.manifest_descriptor));
    for (logical_key, descriptor) in objects {
        let physical = prefix.key_for(logical_key)?;
        let metadata = match store.head(&physical).await {
            Ok(metadata) => metadata,
            Err(error) => {
                return Err(IndexError::Storage(map_object_error(error, logical_key)));
            }
        };
        if metadata.length != descriptor.length || metadata.digest != descriptor.digest {
            return Err(conflict(format!(
                "published object does not match its declared identity: {}",
                logical_key.as_str()
            )));
        }
    }
    Ok(())
}

fn map_object_error(error: ObjectStoreError, key: &StorageKey) -> StorageError {
    StorageError::from_object_store(error, key)
}

/// Publish `candidate` and atomically advance remote `CURRENT` last.
///
/// Returns the durable remote generation on a definitive success, a reconciled
/// success after an ambiguous outcome, or a typed error. Every error path
/// poisons the calling writer (handled by the caller).
pub(crate) async fn publish<S: ObjectStore>(
    store: &S,
    prefix: &RemoteKeyPrefix,
    base: &RemoteBase,
    directory: &dyn Directory,
    candidate: &Candidate,
    current_bytes: &[u8],
    max_current_bytes: u64,
) -> IndexResult<u64> {
    upload_candidate(store, prefix, directory, candidate).await?;
    verify_references(store, prefix, candidate).await?;

    let current_logical = StorageKey::parse(CURRENT_KEY)?;
    let physical = prefix.key_for(&current_logical)?;
    let descriptor = ContentDescriptor::of(current_bytes);
    let limits = TransferLimits::new(max_current_bytes);
    let precondition = match base.digest() {
        Some(digest) => PutPrecondition::IfMatch(digest),
        None => PutPrecondition::IfAbsent,
    };
    match store
        .put(&physical, &descriptor, current_bytes, precondition, &limits)
        .await
    {
        Ok(PutOutcome::Created | PutOutcome::AlreadyPresent) => Ok(candidate.generation),
        Ok(_) => Ok(candidate.generation),
        Err(ObjectStoreError::PreconditionFailed { .. })
        | Err(ObjectStoreError::Conflict { .. }) => Err(conflict(
            "another writer advanced remote CURRENT before this publication".to_owned(),
        )),
        Err(error) if error.is_transient() => {
            // Ambiguous: the conditional PUT may or may not have applied.
            reconcile_ambiguous(
                store,
                prefix,
                base,
                candidate,
                current_bytes,
                max_current_bytes,
            )
            .await
        }
        Err(error) => Err(IndexError::Storage(map_object_error(
            error,
            &current_logical,
        ))),
    }
}

/// Reconcile an ambiguous `CURRENT` publication by re-reading authoritative
/// state. Never assumes success or failure.
async fn reconcile_ambiguous<S: ObjectStore>(
    store: &S,
    prefix: &RemoteKeyPrefix,
    base: &RemoteBase,
    candidate: &Candidate,
    current_bytes: &[u8],
    max_current_bytes: u64,
) -> IndexResult<u64> {
    let current_logical = StorageKey::parse(CURRENT_KEY)?;
    let physical = prefix.key_for(&current_logical)?;
    let limits = TransferLimits::new(max_current_bytes);
    let observed = store.get(&physical, None, &limits).await;
    match observed {
        Ok(bytes) if bytes == current_bytes => {
            // The candidate pointer is visible; references were verified before
            // the CAS attempt, so this is a reconciled success.
            Ok(candidate.generation)
        }
        Ok(bytes) if base.current_bytes.as_deref() == Some(bytes.as_slice()) => {
            Err(IndexError::RecoveryRequired {
                detail:
                    "remote CURRENT publication outcome is ambiguous; base is still authoritative"
                        .to_owned(),
            })
        }
        Ok(_) => Err(conflict(
            "another writer won remote CURRENT while this publication was ambiguous".to_owned(),
        )),
        Err(ObjectStoreError::NotFound { .. }) => Err(IndexError::RecoveryRequired {
            detail: "remote CURRENT is unreadable or absent after an ambiguous publication"
                .to_owned(),
        }),
        Err(_) => Err(IndexError::RecoveryRequired {
            detail: "remote CURRENT is unreadable after an ambiguous publication".to_owned(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_base_digest_is_sha256_of_bytes() {
        let base = RemoteBase {
            current_bytes: Some(b"abc".to_vec()),
        };
        assert_eq!(base.digest(), Some(ContentDigest::sha256_v1(b"abc")));
        assert!(
            RemoteBase {
                current_bytes: None
            }
            .digest()
            .is_none()
        );
    }
}
