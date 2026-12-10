//! Canonical bounded QINT v1 intent and QHIS v1 history codecs (D04-G1).
//!
//! Both records are fixed-width, big-endian and conditional only on one
//! presence tag with a fixed block width. There are no variable-length,
//! collection, provider-token or caller-path fields, so one validated value has
//! exactly one canonical encoding.
//!
//! # QINT v1 layout
//!
//! ```text
//! offset  width  field
//! 0       4      magic "QINT"
//! 4       2      format version (1, big-endian)
//! 6       2      reserved (zero)
//! 8       16     cluster identity
//! 24      8      index identity (big-endian)
//! 32      4      shard ordinal (big-endian, zero-based)
//! 36      8      recovery generation (big-endian)
//! 44      16     grant identity
//! 60      8      expected pointer revision (big-endian)
//! 68      1      base presence (0 = empty, 1 = committed)
//! 69      8?     committed base generation, only if present
//! ...     41?    committed base manifest descriptor, only if present
//! ...     8      actual owner node id
//! ...     8      actual owner incarnation
//! ...     8      actual owner epoch
//! ...     16     actual owner grant identity
//! ...     8      candidate generation (big-endian)
//! ...     41     candidate manifest descriptor
//! ...     16     publication identity
//! end-32  32     SHA-256(domain || all preceding bytes)
//! ```
//!
//! The record is exactly 206 bytes for an empty base and 255 bytes for a
//! committed base.
//!
//! # QHIS v1 layout
//!
//! ```text
//! offset  width  field
//! 0       4      magic "QHIS"
//! 4       2      format version (1, big-endian)
//! 6       2      reserved (zero)
//! 8       16     cluster identity
//! 24      8      index identity (big-endian)
//! 32      4      shard ordinal (big-endian, zero-based)
//! 36      8      committed generation (big-endian)
//! 44      41     manifest descriptor
//! 85      16     publication identity
//! 101     41     intent descriptor
//! 142     32     SHA-256(domain || all preceding bytes)
//! ```
//!
//! The record is exactly 174 bytes. A descriptor is `algorithm tag (u8, 1 =
//! SHA-256 v1) || length (u64) || digest (32 raw bytes)`. Any input above the
//! approved 512-byte cap is rejected before parsing. SHA-256 is provided by the
//! audited RustCrypto `sha2` crate; no cryptographic primitive is implemented
//! here.

use quervant_core::remote::{RemoteBaseGeneration, RemoteGeneration};
use quervant_objectstore::{ContentDescriptor, ContentDigest, DigestAlgorithm};
use sha2::{Digest, Sha256};

use crate::catalog::{ClusterId, IndexId, LogicalShardId};
use crate::control::{Incarnation, NodeId};

use super::metadata::{
    MetadataError, PublicationHistory, PublicationIntent, PublishAttempt, RECORD_LIMIT_BYTES,
};
use super::types::{
    CommittedGeneration, CommittedGenerationId, GrantId, InstalledOwner, OwnerEpoch,
    PointerRevision, PublicationId, RecoveryGeneration,
};

const INTENT_MAGIC: [u8; 4] = *b"QINT";
const HISTORY_MAGIC: [u8; 4] = *b"QHIS";
const FORMAT_VERSION: u16 = 1;
const INTENT_EMPTY_BASE_BYTES: usize = 206;
const INTENT_COMMITTED_BASE_BYTES: usize = 255;
const HISTORY_BYTES: usize = 174;
const HEADER_BYTES: usize = 8;
const CHECKSUM_BYTES: usize = 32;
const INTENT_DOMAIN: &[u8] = b"quervant-publication-intent-v1\0";
const HISTORY_DOMAIN: &[u8] = b"quervant-publication-history-v1\0";
const DESCRIPTOR_ALGORITHM_SHA256_V1: u8 = 1;

fn checksum(domain: &[u8], body: &[u8]) -> [u8; CHECKSUM_BYTES] {
    let mut hasher = Sha256::new();
    hasher.update(domain);
    hasher.update(body);
    let digest = hasher.finalize();
    let mut out = [0u8; CHECKSUM_BYTES];
    out.copy_from_slice(&digest);
    out
}

fn push_shard(out: &mut Vec<u8>, shard: LogicalShardId) {
    out.extend_from_slice(shard.cluster().as_bytes());
    out.extend_from_slice(&shard.index().get().to_be_bytes());
    out.extend_from_slice(&shard.shard().to_be_bytes());
}

fn push_descriptor(out: &mut Vec<u8>, descriptor: ContentDescriptor) -> Result<(), MetadataError> {
    if descriptor.length == 0 {
        return Err(MetadataError::InvalidInput);
    }
    match descriptor.digest.algorithm() {
        DigestAlgorithm::Sha256V1 => out.push(DESCRIPTOR_ALGORITHM_SHA256_V1),
        _ => return Err(MetadataError::UnsupportedFormat),
    }
    out.extend_from_slice(&descriptor.length.to_be_bytes());
    out.extend_from_slice(descriptor.digest.as_bytes());
    Ok(())
}

fn intent_body(intent: &PublicationIntent) -> Result<Vec<u8>, MetadataError> {
    let attempt = intent.attempt();
    let mut out = Vec::with_capacity(INTENT_COMMITTED_BASE_BYTES);
    out.extend_from_slice(&INTENT_MAGIC);
    out.extend_from_slice(&FORMAT_VERSION.to_be_bytes());
    out.extend_from_slice(&[0, 0]);
    push_shard(&mut out, attempt.shard());
    out.extend_from_slice(&attempt.recovery_generation().get().to_be_bytes());
    out.extend_from_slice(attempt.grant_id().as_bytes());
    out.extend_from_slice(&attempt.expected_revision().get().to_be_bytes());
    match attempt.base() {
        RemoteBaseGeneration::Empty => out.push(0),
        RemoteBaseGeneration::Committed(committed) => {
            out.push(1);
            out.extend_from_slice(&committed.generation().to_be_bytes());
            push_descriptor(&mut out, committed.manifest())?;
        }
    }
    let owner = intent.owner();
    out.extend_from_slice(&owner.node_id().get().to_be_bytes());
    out.extend_from_slice(&owner.incarnation().get().to_be_bytes());
    out.extend_from_slice(&owner.epoch().get().to_be_bytes());
    out.extend_from_slice(owner.grant_id().as_bytes());
    out.extend_from_slice(&attempt.candidate().generation().to_be_bytes());
    push_descriptor(&mut out, attempt.candidate().manifest())?;
    out.extend_from_slice(attempt.publication_id().as_bytes());
    Ok(out)
}

impl PublicationIntent {
    /// Encode this validated intent as canonical QINT v1 bytes.
    ///
    /// The returned bytes include the domain-separated SHA-256 checksum.
    pub fn encode(&self) -> Result<Vec<u8>, MetadataError> {
        let mut out = intent_body(self)?;
        let integrity = checksum(INTENT_DOMAIN, &out);
        out.extend_from_slice(&integrity);
        Ok(out)
    }

    /// Decode one canonical QINT v1 record for `expected_shard`.
    ///
    /// Oversized, truncated, trailing, non-canonical, checksum-invalid,
    /// unsupported and internally inconsistent records are rejected. A decoded
    /// intent is an admitted-request image, never authorization or proof.
    pub fn decode(bytes: &[u8], expected_shard: LogicalShardId) -> Result<Self, MetadataError> {
        if bytes.len() as u64 > RECORD_LIMIT_BYTES {
            return Err(MetadataError::RecordTooLarge);
        }
        if bytes.len() < HEADER_BYTES + CHECKSUM_BYTES {
            return Err(MetadataError::CorruptRecord);
        }
        if bytes[..4] != INTENT_MAGIC {
            return Err(MetadataError::CorruptRecord);
        }
        let version = u16::from_be_bytes([bytes[4], bytes[5]]);
        if version != FORMAT_VERSION {
            return Err(MetadataError::UnsupportedFormat);
        }
        if bytes[6] != 0 || bytes[7] != 0 {
            return Err(MetadataError::CorruptRecord);
        }
        let body_len = bytes.len() - CHECKSUM_BYTES;
        if checksum(INTENT_DOMAIN, &bytes[..body_len]) != bytes[body_len..] {
            return Err(MetadataError::CorruptRecord);
        }

        let mut cursor = Cursor::new(&bytes[..body_len], HEADER_BYTES);
        let cluster = cursor.array_16()?;
        let index = cursor.u64()?;
        let ordinal = cursor.u32()?;
        let recovery_generation = cursor.u64()?;
        let grant = cursor.array_16()?;
        let expected_revision = cursor.u64()?;
        let base_present = cursor.presence()?;
        // The base presence tag fixes the exact total record length, so a
        // truncated or extended record is rejected before field construction.
        let expected_len = if base_present {
            INTENT_COMMITTED_BASE_BYTES
        } else {
            INTENT_EMPTY_BASE_BYTES
        };
        if bytes.len() != expected_len {
            return Err(MetadataError::CorruptRecord);
        }
        let base = if base_present {
            let generation = cursor.u64()?;
            let manifest = cursor.descriptor()?;
            Some((generation, manifest))
        } else {
            None
        };
        let owner_node = cursor.u64()?;
        let owner_incarnation = cursor.u64()?;
        let owner_epoch = cursor.u64()?;
        let owner_grant = cursor.array_16()?;
        let candidate_generation = cursor.u64()?;
        let candidate_manifest = cursor.descriptor()?;
        let publication = cursor.array_16()?;
        if cursor.position() != body_len {
            return Err(MetadataError::CorruptRecord);
        }

        let cluster = ClusterId::from_bytes(cluster).map_err(|_| MetadataError::CorruptRecord)?;
        let index = IndexId::new(index).map_err(|_| MetadataError::CorruptRecord)?;
        if cluster != expected_shard.cluster()
            || index != expected_shard.index()
            || ordinal != expected_shard.shard()
        {
            return Err(MetadataError::WrongShard);
        }

        let recovery_generation = RecoveryGeneration::new(recovery_generation)
            .map_err(|_| MetadataError::CorruptRecord)?;
        let grant = GrantId::from_bytes(grant).map_err(|_| MetadataError::CorruptRecord)?;
        let expected_revision =
            PointerRevision::new(expected_revision).map_err(|_| MetadataError::CorruptRecord)?;
        let base = match base {
            None => RemoteBaseGeneration::Empty,
            Some((generation, (algorithm, length, digest))) => {
                let committed = remote_generation(generation, algorithm, length, digest)?;
                RemoteBaseGeneration::Committed(committed)
            }
        };
        let candidate = remote_generation(
            candidate_generation,
            candidate_manifest.0,
            candidate_manifest.1,
            candidate_manifest.2,
        )?;
        let node = NodeId::new(owner_node).map_err(|_| MetadataError::CorruptRecord)?;
        let incarnation =
            Incarnation::new(owner_incarnation).map_err(|_| MetadataError::CorruptRecord)?;
        let epoch = OwnerEpoch::new(owner_epoch).map_err(|_| MetadataError::CorruptRecord)?;
        let owner_grant =
            GrantId::from_bytes(owner_grant).map_err(|_| MetadataError::CorruptRecord)?;
        let owner = InstalledOwner::new(node, incarnation, epoch, owner_grant, recovery_generation)
            .map_err(|_| MetadataError::CorruptRecord)?;
        let publication_id =
            PublicationId::from_bytes(publication).map_err(|_| MetadataError::CorruptRecord)?;

        let attempt = PublishAttempt::new(
            expected_shard,
            recovery_generation,
            grant,
            expected_revision,
            base,
            candidate,
            publication_id,
        )
        .map_err(map_construction_error)?;
        PublicationIntent::new(attempt, owner).map_err(map_construction_error)
    }
}

fn remote_generation(
    generation: u64,
    algorithm: u8,
    length: u64,
    digest: [u8; 32],
) -> Result<RemoteGeneration, MetadataError> {
    if algorithm != DESCRIPTOR_ALGORITHM_SHA256_V1 {
        return Err(MetadataError::UnsupportedFormat);
    }
    if length == 0 {
        return Err(MetadataError::CorruptRecord);
    }
    RemoteGeneration::new(
        generation,
        ContentDescriptor::new(length, ContentDigest::from_sha256_v1_bytes(digest)),
    )
    .map_err(|_| MetadataError::CorruptRecord)
}

fn map_construction_error(error: MetadataError) -> MetadataError {
    match error {
        MetadataError::UnsupportedFormat => error,
        _ => MetadataError::CorruptRecord,
    }
}

fn map_publication_error(error: super::types::PublicationError) -> MetadataError {
    match error {
        super::types::PublicationError::UnsupportedFormat => MetadataError::UnsupportedFormat,
        super::types::PublicationError::RecordTooLarge => MetadataError::RecordTooLarge,
        _ => MetadataError::CorruptRecord,
    }
}

fn history_body(history: &PublicationHistory) -> Result<Vec<u8>, MetadataError> {
    let mut out = Vec::with_capacity(HISTORY_BYTES);
    out.extend_from_slice(&HISTORY_MAGIC);
    out.extend_from_slice(&FORMAT_VERSION.to_be_bytes());
    out.extend_from_slice(&[0, 0]);
    push_shard(&mut out, history.shard());
    out.extend_from_slice(&history.generation().get().to_be_bytes());
    push_descriptor(&mut out, history.manifest())?;
    out.extend_from_slice(history.publication_id().as_bytes());
    push_descriptor(&mut out, history.intent())?;
    Ok(out)
}

impl PublicationHistory {
    /// Encode this validated history record as canonical QHIS v1 bytes.
    pub fn encode(&self) -> Result<Vec<u8>, MetadataError> {
        let mut out = history_body(self)?;
        let integrity = checksum(HISTORY_DOMAIN, &out);
        out.extend_from_slice(&integrity);
        Ok(out)
    }

    /// Decode one canonical QHIS v1 record for `expected_shard`.
    pub fn decode(bytes: &[u8], expected_shard: LogicalShardId) -> Result<Self, MetadataError> {
        if bytes.len() as u64 > RECORD_LIMIT_BYTES {
            return Err(MetadataError::RecordTooLarge);
        }
        if bytes.len() < HEADER_BYTES + CHECKSUM_BYTES {
            return Err(MetadataError::CorruptRecord);
        }
        if bytes[..4] != HISTORY_MAGIC {
            return Err(MetadataError::CorruptRecord);
        }
        let version = u16::from_be_bytes([bytes[4], bytes[5]]);
        if version != FORMAT_VERSION {
            return Err(MetadataError::UnsupportedFormat);
        }
        if bytes[6] != 0 || bytes[7] != 0 {
            return Err(MetadataError::CorruptRecord);
        }
        if bytes.len() != HISTORY_BYTES {
            return Err(MetadataError::CorruptRecord);
        }
        let body_len = bytes.len() - CHECKSUM_BYTES;
        if checksum(HISTORY_DOMAIN, &bytes[..body_len]) != bytes[body_len..] {
            return Err(MetadataError::CorruptRecord);
        }

        let mut cursor = Cursor::new(&bytes[..body_len], HEADER_BYTES);
        let cluster = cursor.array_16()?;
        let index = cursor.u64()?;
        let ordinal = cursor.u32()?;
        let generation = cursor.u64()?;
        let manifest = cursor.descriptor()?;
        let publication = cursor.array_16()?;
        let intent = cursor.descriptor()?;
        if cursor.position() != body_len {
            return Err(MetadataError::CorruptRecord);
        }

        let cluster = ClusterId::from_bytes(cluster).map_err(|_| MetadataError::CorruptRecord)?;
        let index = IndexId::new(index).map_err(|_| MetadataError::CorruptRecord)?;
        if cluster != expected_shard.cluster()
            || index != expected_shard.index()
            || ordinal != expected_shard.shard()
        {
            return Err(MetadataError::WrongShard);
        }

        let generation =
            CommittedGenerationId::new(generation).map_err(|_| MetadataError::CorruptRecord)?;
        let publication_id =
            PublicationId::from_bytes(publication).map_err(|_| MetadataError::CorruptRecord)?;
        let committed = CommittedGeneration::new(
            generation,
            descriptor_from(manifest)?,
            publication_id,
            descriptor_from(intent)?,
        )
        .map_err(map_publication_error)?;
        PublicationHistory::new(expected_shard, committed).map_err(map_construction_error)
    }
}

fn descriptor_from(
    (algorithm, length, digest): (u8, u64, [u8; 32]),
) -> Result<ContentDescriptor, MetadataError> {
    if algorithm != DESCRIPTOR_ALGORITHM_SHA256_V1 {
        return Err(MetadataError::UnsupportedFormat);
    }
    if length == 0 {
        return Err(MetadataError::CorruptRecord);
    }
    Ok(ContentDescriptor::new(
        length,
        ContentDigest::from_sha256_v1_bytes(digest),
    ))
}

struct Cursor<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8], position: usize) -> Self {
        Self { bytes, position }
    }

    fn position(&self) -> usize {
        self.position
    }

    fn take(&mut self, width: usize) -> Result<&'a [u8], MetadataError> {
        let end = self
            .position
            .checked_add(width)
            .ok_or(MetadataError::CorruptRecord)?;
        if end > self.bytes.len() {
            return Err(MetadataError::CorruptRecord);
        }
        let slice = &self.bytes[self.position..end];
        self.position = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, MetadataError> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, MetadataError> {
        let bytes = self.take(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn u64(&mut self) -> Result<u64, MetadataError> {
        let bytes = self.take(8)?;
        let mut value = [0u8; 8];
        value.copy_from_slice(bytes);
        Ok(u64::from_be_bytes(value))
    }

    fn array_16(&mut self) -> Result<[u8; 16], MetadataError> {
        let bytes = self.take(16)?;
        let mut value = [0u8; 16];
        value.copy_from_slice(bytes);
        Ok(value)
    }

    fn array_32(&mut self) -> Result<[u8; 32], MetadataError> {
        let bytes = self.take(32)?;
        let mut value = [0u8; 32];
        value.copy_from_slice(bytes);
        Ok(value)
    }

    fn presence(&mut self) -> Result<bool, MetadataError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(MetadataError::CorruptRecord),
        }
    }

    fn descriptor(&mut self) -> Result<(u8, u64, [u8; 32]), MetadataError> {
        let algorithm = self.u8()?;
        let length = self.u64()?;
        let digest = self.array_32()?;
        Ok((algorithm, length, digest))
    }
}
