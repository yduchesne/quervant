//! Canonical shard-scoped ObjectStore key construction (D04-C).
//!
//! Keys are derived only from validated typed identities. Callers cannot
//! supply an arbitrary authority path, provider token or filename component.
//! The data-plane suffixes are content-addressed; the authority suffixes are
//! the sole pointer, immutable intents and immutable history.

use quervant_objectstore::{ContentDescriptor, ContentDigest, DigestAlgorithm, ObjectKey};

use crate::catalog::LogicalShardId;

use super::types::{CommittedGenerationId, PublicationError, PublicationId, PublicationResult};

fn shard_prefix(shard: LogicalShardId) -> String {
    format!(
        "quervant/v1/clusters/{}/indexes/{}/shards/{:08x}/",
        shard.cluster(),
        shard.index(),
        shard.shard()
    )
}

fn parse_key(text: String) -> PublicationResult<ObjectKey> {
    ObjectKey::parse(text).map_err(|_| PublicationError::InvalidKey)
}

fn digest_hex(digest: ContentDigest) -> PublicationResult<String> {
    match digest.algorithm() {
        DigestAlgorithm::Sha256V1 => Ok(digest.to_hex()),
        _ => Err(PublicationError::UnsupportedFormat),
    }
}

fn manifest_digest_hex(descriptor: ContentDescriptor) -> PublicationResult<String> {
    if descriptor.length == 0 {
        return Err(PublicationError::InvalidInput);
    }
    digest_hex(descriptor.digest)
}

/// The sole authority pointer key: `authority/CURRENT`.
pub fn pointer_key(shard: LogicalShardId) -> PublicationResult<ObjectKey> {
    parse_key(format!("{}authority/CURRENT", shard_prefix(shard)))
}

/// The immutable publication intent key for one candidate generation.
pub fn intent_key(
    shard: LogicalShardId,
    generation: CommittedGenerationId,
    publication_id: PublicationId,
) -> PublicationResult<ObjectKey> {
    parse_key(format!(
        "{}authority/intents/g-{:016x}-{}.intent",
        shard_prefix(shard),
        generation.get(),
        publication_id
    ))
}

/// The immutable confirmed-history key for one generation.
pub fn history_key(
    shard: LogicalShardId,
    generation: CommittedGenerationId,
) -> PublicationResult<ObjectKey> {
    parse_key(format!(
        "{}authority/history/g-{:016x}.commit",
        shard_prefix(shard),
        generation.get()
    ))
}

/// The immutable manifest key: generation plus manifest content digest.
///
/// The descriptor must be a nonempty SHA-256 v1 descriptor. Publication ID is
/// deliberately absent: identical manifest bytes at one generation share one
/// immutable key while a different digest produces a different key.
pub fn manifest_key(
    shard: LogicalShardId,
    generation: CommittedGenerationId,
    manifest: ContentDescriptor,
) -> PublicationResult<ObjectKey> {
    parse_key(format!(
        "{}data/index/manifests/g-{:016x}-{}.manifest",
        shard_prefix(shard),
        generation.get(),
        manifest_digest_hex(manifest)?
    ))
}

/// The immutable content-addressed segment key.
pub fn segment_key(shard: LogicalShardId, digest: ContentDigest) -> PublicationResult<ObjectKey> {
    parse_key(format!(
        "{}data/index/segments/{}.seg",
        shard_prefix(shard),
        digest_hex(digest)?
    ))
}

/// The immutable content-addressed state key.
pub fn state_key(shard: LogicalShardId, digest: ContentDigest) -> PublicationResult<ObjectKey> {
    parse_key(format!(
        "{}data/index/state/{}.state",
        shard_prefix(shard),
        digest_hex(digest)?
    ))
}
