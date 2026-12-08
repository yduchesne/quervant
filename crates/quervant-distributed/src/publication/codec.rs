//! Canonical bounded QPUB v1 pointer codec (D04-C).
//!
//! The record uses fixed-width big-endian fields and conditional fixed-width
//! optional blocks. There are no variable-length, collection, provider-token
//! or arbitrary-path fields. Encoding and decoding are pure: they perform no
//! I/O and prove nothing about durable publication or provider CAS.
//!
//! # Wire layout
//!
//! ```text
//! offset  width  field
//! 0       4      magic "QPUB"
//! 4       2      format version (1, big-endian)
//! 6       2      reserved (zero)
//! 8       16     cluster identity
//! 24      8      index identity (big-endian)
//! 32      4      shard ordinal (big-endian, zero-based)
//! 36      8      pointer revision (big-endian)
//! 44      8      recovery generation (big-endian)
//! 52      1      pointer state (1 = Normal, 2 = Recovering)
//! 53      1      recovery-operation presence (0/1)
//! 54      16?    recovery-operation identity, only if present
//! ...     1      installed-owner presence (0/1)
//! ...     8?     node id, only if owner present
//! ...     8?     incarnation, only if owner present
//! ...     8?     owner epoch, only if owner present
//! ...     16?    grant identity, only if owner present
//! ...     1      committed-generation presence (0/1)
//! ...     8?     committed generation, only if present
//! ...     41?    manifest descriptor, only if present
//! ...     16?    publication identity, only if present
//! ...     41?    intent descriptor, only if present
//! end-32  32     SHA-256(domain || all preceding bytes)
//! ```
//!
//! A descriptor is `algorithm tag (u8, 1 = SHA-256 v1) || length (u64) ||
//! digest (32 raw bytes)`. The minimum record is 88 bytes and the maximum valid
//! option combination is 250 bytes; any input above the approved 512-byte hard
//! cap is rejected before parsing.

use sha2::{Digest, Sha256};

use quervant_objectstore::{ContentDescriptor, ContentDigest, DigestAlgorithm};

use crate::catalog::{ClusterId, IndexId, LogicalShardId};
use crate::control::{Incarnation, NodeId};

use super::types::{
    CommittedGeneration, CommittedGenerationId, GrantId, InstalledOwner, OwnerEpoch,
    PointerRevision, PointerState, PublicationError, PublicationId, PublicationPointer,
    PublicationResult, RecoveryGeneration, RecoveryOperationId,
};

const MAGIC: [u8; 4] = *b"QPUB";
const FORMAT_VERSION: u16 = 1;
const MIN_RECORD_BYTES: usize = 88;
pub(super) const MAX_RECORD_BYTES: usize = 512;
const CHECKSUM_BYTES: usize = 32;
const DOMAIN: &[u8] = b"quervant-publication-pointer-v1\0";
const DESCRIPTOR_ALGORITHM_SHA256_V1: u8 = 1;

fn checksum(body: &[u8]) -> [u8; CHECKSUM_BYTES] {
    let mut hasher = Sha256::new();
    hasher.update(DOMAIN);
    hasher.update(body);
    let digest = hasher.finalize();
    let mut out = [0u8; CHECKSUM_BYTES];
    out.copy_from_slice(&digest);
    out
}

fn push_descriptor(out: &mut Vec<u8>, descriptor: ContentDescriptor) -> PublicationResult<()> {
    let tag = match descriptor.digest.algorithm() {
        DigestAlgorithm::Sha256V1 => DESCRIPTOR_ALGORITHM_SHA256_V1,
        _ => return Err(PublicationError::UnsupportedFormat),
    };
    out.push(tag);
    out.extend_from_slice(&descriptor.length.to_be_bytes());
    out.extend_from_slice(descriptor.digest.as_bytes());
    Ok(())
}

impl PublicationPointer {
    /// Encode this validated pointer as a canonical QPUB v1 record.
    ///
    /// The returned bytes include the domain-separated SHA-256 checksum. This
    /// method allocates only the encoded record and performs no I/O.
    pub fn encode(&self) -> PublicationResult<Vec<u8>> {
        self.validate().map_err(|error| match error {
            PublicationError::LimitExceeded | PublicationError::UnsupportedFormat => error,
            _ => PublicationError::InvalidInput,
        })?;

        let mut out = Vec::with_capacity(MAX_RECORD_BYTES);
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&FORMAT_VERSION.to_be_bytes());
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(self.shard.cluster().as_bytes());
        out.extend_from_slice(&self.shard.index().get().to_be_bytes());
        out.extend_from_slice(&self.shard.shard().to_be_bytes());
        out.extend_from_slice(&self.revision.get().to_be_bytes());
        out.extend_from_slice(&self.recovery_generation.get().to_be_bytes());
        out.push(self.state.tag());

        match self.recovery_operation {
            Some(operation) => {
                out.push(1);
                out.extend_from_slice(operation.as_bytes());
            }
            None => out.push(0),
        }

        match self.owner {
            Some(owner) => {
                out.push(1);
                out.extend_from_slice(&owner.node_id().get().to_be_bytes());
                out.extend_from_slice(&owner.incarnation().get().to_be_bytes());
                out.extend_from_slice(&owner.epoch().get().to_be_bytes());
                out.extend_from_slice(owner.grant_id().as_bytes());
            }
            None => out.push(0),
        }

        match self.committed {
            Some(committed) => {
                out.push(1);
                out.extend_from_slice(&committed.generation().get().to_be_bytes());
                push_descriptor(&mut out, committed.manifest())?;
                out.extend_from_slice(committed.publication_id().as_bytes());
                push_descriptor(&mut out, committed.intent())?;
            }
            None => out.push(0),
        }

        let integrity = checksum(&out);
        out.extend_from_slice(&integrity);
        Ok(out)
    }

    /// Decode one canonical QPUB v1 record for `expected_shard`.
    ///
    /// Rejects oversized, truncated, trailing, non-canonical, checksum-invalid,
    /// unsupported or internally inconsistent records. A decoded value remains
    /// a structural proposal, not evidence of durable publication.
    pub fn decode(bytes: &[u8], expected_shard: LogicalShardId) -> PublicationResult<Self> {
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(PublicationError::RecordTooLarge);
        }
        if bytes.len() < MIN_RECORD_BYTES {
            return Err(PublicationError::CorruptRecord);
        }

        if bytes[..4] != MAGIC {
            return Err(PublicationError::CorruptRecord);
        }
        let version = u16::from_be_bytes([bytes[4], bytes[5]]);
        if version != FORMAT_VERSION {
            return Err(PublicationError::UnsupportedFormat);
        }
        if bytes[6] != 0 || bytes[7] != 0 {
            return Err(PublicationError::CorruptRecord);
        }

        let body_len = bytes.len() - CHECKSUM_BYTES;
        let mut cursor = Cursor::new(&bytes[..body_len], 8);
        let cluster_bytes = cursor.array_16()?;
        let index = cursor.u64()?;
        let shard = cursor.u32()?;
        let revision = cursor.u64()?;
        let recovery_generation = cursor.u64()?;
        let state_tag = cursor.u8()?;
        let operation_present = cursor.presence()?;
        let operation = if operation_present {
            Some(cursor.array_16()?)
        } else {
            None
        };

        let owner_present = cursor.presence()?;
        let owner = if owner_present {
            let node = cursor.u64()?;
            let incarnation = cursor.u64()?;
            let epoch = cursor.u64()?;
            let grant = cursor.array_16()?;
            Some((node, incarnation, epoch, grant))
        } else {
            None
        };

        let committed_present = cursor.presence()?;
        let committed = if committed_present {
            let generation = cursor.u64()?;
            let manifest_algorithm = cursor.u8()?;
            let manifest_length = cursor.u64()?;
            let manifest_digest = cursor.array_32()?;
            let publication_id = cursor.array_16()?;
            let intent_algorithm = cursor.u8()?;
            let intent_length = cursor.u64()?;
            let intent_digest = cursor.array_32()?;
            Some((
                generation,
                manifest_algorithm,
                manifest_length,
                manifest_digest,
                publication_id,
                intent_algorithm,
                intent_length,
                intent_digest,
            ))
        } else {
            None
        };

        // Exact payload consumption: no trailing bytes before the checksum.
        if cursor.position() != body_len {
            return Err(PublicationError::CorruptRecord);
        }

        if checksum(&bytes[..body_len]) != bytes[body_len..] {
            return Err(PublicationError::ChecksumMismatch);
        }

        // Format/algorithm tags are interpreted only after checksum
        // verification, so a merely corrupt checksum is reported as such.
        if let Some((_, manifest_algorithm, _, _, _, intent_algorithm, _, _)) = committed
            && (manifest_algorithm != DESCRIPTOR_ALGORITHM_SHA256_V1
                || intent_algorithm != DESCRIPTOR_ALGORITHM_SHA256_V1)
        {
            return Err(PublicationError::UnsupportedFormat);
        }

        let state = PointerState::from_tag(state_tag)?;
        let cluster =
            ClusterId::from_bytes(cluster_bytes).map_err(|_| PublicationError::CorruptRecord)?;
        let index = IndexId::new(index).map_err(|_| PublicationError::CorruptRecord)?;
        if cluster != expected_shard.cluster()
            || index != expected_shard.index()
            || shard != expected_shard.shard()
        {
            return Err(PublicationError::WrongShard);
        }

        let revision =
            PointerRevision::new(revision).map_err(|_| PublicationError::CorruptRecord)?;
        let recovery_generation = RecoveryGeneration::new(recovery_generation)
            .map_err(|_| PublicationError::CorruptRecord)?;
        let operation = operation
            .map(RecoveryOperationId::from_bytes)
            .transpose()
            .map_err(|_| PublicationError::CorruptRecord)?;

        let owner = owner
            .map(|(node, incarnation, epoch, grant)| {
                let node = NodeId::new(node).map_err(|_| PublicationError::CorruptRecord)?;
                let incarnation =
                    Incarnation::new(incarnation).map_err(|_| PublicationError::CorruptRecord)?;
                let epoch = OwnerEpoch::new(epoch).map_err(|_| PublicationError::CorruptRecord)?;
                let grant =
                    GrantId::from_bytes(grant).map_err(|_| PublicationError::CorruptRecord)?;
                InstalledOwner::new(node, incarnation, epoch, grant, recovery_generation)
                    .map_err(|_| PublicationError::CorruptRecord)
            })
            .transpose()?;

        let committed = committed
            .map(
                |(
                    generation,
                    _manifest_algorithm,
                    manifest_length,
                    manifest_digest,
                    publication_id,
                    _intent_algorithm,
                    intent_length,
                    intent_digest,
                )| {
                    let generation = CommittedGenerationId::new(generation)
                        .map_err(|_| PublicationError::CorruptRecord)?;
                    let manifest = ContentDescriptor::new(
                        manifest_length,
                        ContentDigest::from_sha256_v1_bytes(manifest_digest),
                    );
                    let publication_id = PublicationId::from_bytes(publication_id)
                        .map_err(|_| PublicationError::CorruptRecord)?;
                    let intent = ContentDescriptor::new(
                        intent_length,
                        ContentDigest::from_sha256_v1_bytes(intent_digest),
                    );
                    CommittedGeneration::new(generation, manifest, publication_id, intent).map_err(
                        |error| match error {
                            PublicationError::UnsupportedFormat => error,
                            _ => PublicationError::CorruptRecord,
                        },
                    )
                },
            )
            .transpose()?;

        PublicationPointer::from_parts(
            expected_shard,
            revision,
            recovery_generation,
            state,
            operation,
            owner,
            committed,
        )
        .map_err(|error| match error {
            PublicationError::UnsupportedFormat => error,
            _ => PublicationError::CorruptRecord,
        })
    }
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

    fn take(&mut self, width: usize) -> PublicationResult<&'a [u8]> {
        let end = self
            .position
            .checked_add(width)
            .ok_or(PublicationError::CorruptRecord)?;
        if end > self.bytes.len() {
            return Err(PublicationError::CorruptRecord);
        }
        let slice = &self.bytes[self.position..end];
        self.position = end;
        Ok(slice)
    }

    fn u8(&mut self) -> PublicationResult<u8> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> PublicationResult<u32> {
        let bytes = self.take(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn u64(&mut self) -> PublicationResult<u64> {
        let bytes = self.take(8)?;
        let mut value = [0u8; 8];
        value.copy_from_slice(bytes);
        Ok(u64::from_be_bytes(value))
    }

    fn array_16(&mut self) -> PublicationResult<[u8; 16]> {
        let bytes = self.take(16)?;
        let mut value = [0u8; 16];
        value.copy_from_slice(bytes);
        Ok(value)
    }

    fn array_32(&mut self) -> PublicationResult<[u8; 32]> {
        let bytes = self.take(32)?;
        let mut value = [0u8; 32];
        value.copy_from_slice(bytes);
        Ok(value)
    }

    fn presence(&mut self) -> PublicationResult<bool> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(PublicationError::CorruptRecord),
        }
    }
}
