//! D04-P1 catalog record codec tests (I1, I2, I3 record layer).
//!
//! Every expected byte string here is assembled independently field by field
//! (never by calling the production encoder first) and wrapped in the QCAT
//! envelope with a locally computed SHA-256. The production encoder must match
//! those bytes exactly and the decoder must then reproduce the same value.

use sha2::{Digest, Sha256};

use super::codec::{
    GrantAllocation, GrantRecord, MAX_RECORD_BYTES, ProvisioningRecord, RecoveryControl,
    provisioning_bitmap_len,
};
use super::types::{
    CatalogError, ClusterId, EntryVersion, IndexId, IndexLifecycle, LogicalShardId, OperationId,
    ProvisioningOperationId, RoutingTopology, SchemaVersion,
};

const CID_BYTES: [u8; 16] = [0x21; 16];
const SCHEMA_SHA: [u8; 32] = [0x5a; 32];

fn cid() -> ClusterId {
    ClusterId::from_bytes(CID_BYTES).unwrap()
}

fn index(value: u64) -> IndexId {
    IndexId::new(value).unwrap()
}

fn operation(byte: u8) -> ProvisioningOperationId {
    ProvisioningOperationId::from_bytes([byte; 16]).unwrap()
}

fn routing(count: u32) -> RoutingTopology {
    RoutingTopology::new(count).unwrap()
}

fn qcat(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut frame = Vec::new();
    frame.extend_from_slice(b"QCAT");
    frame.extend_from_slice(&1u16.to_be_bytes());
    frame.push(kind);
    frame.push(0);
    frame.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
    frame.extend_from_slice(body);
    let mut hasher = Sha256::new();
    hasher.update(b"quervant-catalog-record-v1\0");
    hasher.update(&frame);
    let mut out = frame;
    out.extend_from_slice(&hasher.finalize());
    out
}

fn provisioning_body(shard_count: u32, hash: u16, version: u64, bitmap: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&CID_BYTES);
    body.extend_from_slice(&1u64.to_be_bytes());
    body.extend_from_slice(&[0x77u8; 16]);
    body.extend_from_slice(&1u64.to_be_bytes());
    body.extend_from_slice(&SCHEMA_SHA);
    body.extend_from_slice(&shard_count.to_be_bytes());
    body.extend_from_slice(&hash.to_be_bytes());
    body.extend_from_slice(&version.to_be_bytes());
    body.extend_from_slice(&u16::try_from(bitmap.len()).unwrap().to_be_bytes());
    body.extend_from_slice(bitmap);
    body
}

fn grant_body(flags: u8, generation: u64) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&CID_BYTES);
    body.extend_from_slice(&1u64.to_be_bytes());
    body.extend_from_slice(&3u32.to_be_bytes());
    body.extend_from_slice(&generation.to_be_bytes());
    body.push(flags);
    body
}

/// Independently assemble the populated kind-7 fields in wire order.
struct Populated {
    generation: u64,
    highest_epoch: u64,
    grant_id: [u8; 16],
    node: u64,
    incarnation: u64,
    assignment_revision: u64,
    schema_version: u64,
    schema_sha: [u8; 32],
    shard_count: u32,
    routing_hash_tag: u16,
    routing_version: u64,
}

impl Populated {
    fn valid() -> Self {
        let mut grant_id = [0u8; 16];
        grant_id[..8].copy_from_slice(&1u64.to_be_bytes());
        grant_id[8..].copy_from_slice(&7u64.to_be_bytes());
        Self {
            generation: 1,
            highest_epoch: 7,
            grant_id,
            node: 0x0102_0304_0506_0708,
            incarnation: 3,
            assignment_revision: 4,
            schema_version: 2,
            schema_sha: SCHEMA_SHA,
            shard_count: 16,
            routing_hash_tag: 1,
            routing_version: 1,
        }
    }

    fn body(&self) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&CID_BYTES);
        body.extend_from_slice(&1u64.to_be_bytes());
        body.extend_from_slice(&3u32.to_be_bytes());
        body.extend_from_slice(&self.generation.to_be_bytes());
        body.push(3);
        body.extend_from_slice(&self.highest_epoch.to_be_bytes());
        body.extend_from_slice(&self.grant_id);
        body.extend_from_slice(&self.node.to_be_bytes());
        body.extend_from_slice(&self.incarnation.to_be_bytes());
        body.extend_from_slice(&self.assignment_revision.to_be_bytes());
        body.extend_from_slice(&self.schema_version.to_be_bytes());
        body.extend_from_slice(&self.schema_sha);
        body.extend_from_slice(&self.shard_count.to_be_bytes());
        body.extend_from_slice(&self.routing_hash_tag.to_be_bytes());
        body.extend_from_slice(&self.routing_version.to_be_bytes());
        body
    }

    fn record(&self) -> GrantRecord {
        GrantRecord {
            grant_id: self.grant_id,
            node: self.node,
            incarnation: self.incarnation,
            assignment_revision: self.assignment_revision,
            schema_version: self.schema_version,
            schema_sha: self.schema_sha,
            routing_shard_count: self.shard_count,
            routing_hash_tag: self.routing_hash_tag,
            routing_version: self.routing_version,
        }
    }
}

fn recovery_body(generation: u64, phase: u8, present: u8) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&CID_BYTES);
    body.extend_from_slice(&1u64.to_be_bytes());
    body.extend_from_slice(&3u32.to_be_bytes());
    body.extend_from_slice(&generation.to_be_bytes());
    body.push(phase);
    body.push(present);
    body
}

// ---------------------------------------------------------------------------
// Lifecycle and typed identity (I1).
// ---------------------------------------------------------------------------

#[test]
fn lifecycle_tags_preserve_history_and_add_the_two_authorized_states() {
    for (tag, lifecycle) in [
        (1, IndexLifecycle::Creating),
        (2, IndexLifecycle::DeletingUnprovisioned),
        (3, IndexLifecycle::Deleted),
        (4, IndexLifecycle::Provisioning),
        (5, IndexLifecycle::Provisioned),
        (6, IndexLifecycle::Active),
    ] {
        assert_eq!(lifecycle.tag(), tag);
        assert_eq!(IndexLifecycle::from_tag(tag).unwrap(), lifecycle);
    }
    for tag in [0u8, 7, 255] {
        assert_eq!(
            IndexLifecycle::from_tag(tag).unwrap_err(),
            CatalogError::CorruptMetadata
        );
    }
    assert_eq!(IndexLifecycle::Creating.to_string(), "Creating");
    assert_eq!(IndexLifecycle::Provisioning.to_string(), "Provisioning");
    assert_eq!(IndexLifecycle::Provisioned.to_string(), "Provisioned");
    assert_eq!(IndexLifecycle::Active.to_string(), "Active");

    for lifecycle in [
        IndexLifecycle::Creating,
        IndexLifecycle::Provisioning,
        IndexLifecycle::Provisioned,
        IndexLifecycle::Active,
    ] {
        assert!(lifecycle.admits_placement());
    }
    for lifecycle in [
        IndexLifecycle::DeletingUnprovisioned,
        IndexLifecycle::Deleted,
    ] {
        assert!(!lifecycle.admits_placement());
        assert!(!lifecycle.admits_schema_replacement());
        assert!(!lifecycle.admits_unprovisioned_delete());
    }
    assert!(IndexLifecycle::Creating.admits_schema_replacement());
    assert!(IndexLifecycle::Creating.admits_unprovisioned_delete());
    assert!(!IndexLifecycle::Provisioning.admits_schema_replacement());
    assert!(!IndexLifecycle::Provisioned.admits_schema_replacement());
    assert!(!IndexLifecycle::Active.admits_schema_replacement());
    assert!(!IndexLifecycle::Active.admits_unprovisioned_delete());
}

#[test]
fn provisioning_operation_identity_is_nonzero_and_distinct() {
    let op = OperationId::from_bytes([0x11; 16]).unwrap();
    let provisioning = ProvisioningOperationId::new(op);
    assert_eq!(provisioning.operation_id(), op);
    assert_eq!(provisioning.as_bytes(), op.as_bytes());
    assert_eq!(
        ProvisioningOperationId::parse(&provisioning.to_string()).unwrap(),
        provisioning
    );
    assert_eq!(
        ProvisioningOperationId::from_bytes([0u8; 16]).unwrap_err(),
        CatalogError::InvalidInput
    );
    assert_eq!(
        ProvisioningOperationId::parse("not-hex").unwrap_err(),
        CatalogError::InvalidInput
    );
    assert_eq!(
        format!("{provisioning:?}"),
        format!("ProvisioningOperationId({provisioning})")
    );
}

// ---------------------------------------------------------------------------
// Kind 6 — provisioning progress bitmap (I2).
// ---------------------------------------------------------------------------

#[test]
fn provisioning_record_golden_bytes_and_canonical_reencode() {
    let mut record = ProvisioningRecord::new(
        cid(),
        index(1),
        operation(0x77),
        SchemaVersion::INITIAL,
        SCHEMA_SHA,
        routing(9),
    );
    assert_eq!(record.bitmap, vec![0, 0]);
    record.set_bit(0).unwrap();
    record.set_bit(8).unwrap();

    let expected = qcat(6, &provisioning_body(9, 1, 1, &[0b0000_0001, 0b0000_0001]));
    assert_eq!(record.encode().unwrap(), expected);
    let decoded = ProvisioningRecord::decode(&expected).unwrap();
    assert_eq!(decoded, record);
    assert_eq!(decoded.encode().unwrap(), expected);
    assert_eq!(decoded.cluster_id, cid());
    assert_eq!(decoded.index_id, index(1));
    assert_eq!(decoded.operation, operation(0x77));
    assert_eq!(decoded.schema_version, SchemaVersion::INITIAL);
    assert_eq!(decoded.schema_sha, SCHEMA_SHA);
    assert_eq!(decoded.routing, routing(9));
    assert!(decoded.bit(0).unwrap());
    assert!(decoded.bit(8).unwrap());
    assert!(!decoded.bit(1).unwrap());
    assert!(!decoded.is_complete());
}

#[test]
fn provisioning_bitmap_canonical_lengths_and_bits() {
    for (count, expected_len) in [(1, 1), (8, 1), (9, 2), (16, 2), (1024, 128)] {
        assert_eq!(provisioning_bitmap_len(count).unwrap(), expected_len);
        let mut record = ProvisioningRecord::new(
            cid(),
            index(2),
            operation(1),
            SchemaVersion::INITIAL,
            SCHEMA_SHA,
            routing(count),
        );
        assert_eq!(record.bitmap.len(), expected_len);
        // Set the first, last and a middle shard; nothing may clear another bit.
        let touched = [0u32, count / 2, count - 1];
        for shard in touched.iter().copied().chain(touched.iter().copied()) {
            record.set_bit(shard).unwrap();
        }
        let distinct: std::collections::BTreeSet<u32> = touched.iter().copied().collect();
        for shard in 0..count {
            assert_eq!(record.bit(shard), Ok(distinct.contains(&shard)));
        }
        let bytes = record.encode().unwrap();
        assert_eq!(ProvisioningRecord::decode(&bytes).unwrap(), record);
        assert_eq!(record.is_complete(), distinct.len() as u32 == count);
        // Every shard makes it complete.
        for shard in 0..count {
            record.set_bit(shard).unwrap();
        }
        assert!(record.is_complete());
        assert_eq!(
            ProvisioningRecord::decode(&record.encode().unwrap()).unwrap(),
            record
        );
        assert_eq!(record.bit(count).unwrap_err(), CatalogError::InvalidInput);
        assert_eq!(
            record.set_bit(count).unwrap_err(),
            CatalogError::InvalidInput
        );
    }
    for count in [0, 1025, u32::MAX] {
        assert_eq!(
            provisioning_bitmap_len(count).unwrap_err(),
            CatalogError::InvalidInput
        );
    }
}

#[test]
fn provisioning_record_rejects_noncanonical_and_foreign_shapes() {
    // Unused high bits of the final byte must be zero.
    let bad_tail = qcat(6, &provisioning_body(1, 1, 1, &[0b0000_0010]));
    assert_eq!(
        ProvisioningRecord::decode(&bad_tail).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    // Wrong bitmap length for the declared shard count.
    for (count, bitmap) in [
        (9u32, vec![0u8; 1]),
        (8u32, vec![0u8; 2]),
        (1u32, vec![0u8; 2]),
        (0u32, vec![0u8; 1]),
        (1025u32, vec![0u8; 129]),
    ] {
        let bytes = qcat(6, &provisioning_body(count, 1, 1, &bitmap));
        assert!(
            ProvisioningRecord::decode(&bytes).is_err(),
            "count {count} with bitmap length {} must be rejected",
            bitmap.len()
        );
    }
    // Unsupported routing hash/version.
    for (hash, version) in [(2u16, 1u64), (1, 2)] {
        let bytes = qcat(6, &provisioning_body(1, hash, version, &[0]));
        assert_eq!(
            ProvisioningRecord::decode(&bytes).unwrap_err(),
            CatalogError::UnsupportedFormat
        );
    }
    // Truncated body, extra trailing body byte, and a wrong record kind.
    let good = qcat(6, &provisioning_body(1, 1, 1, &[0]));
    assert_eq!(
        ProvisioningRecord::decode(&good[..good.len() - 1]).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    let mut extra = provisioning_body(1, 1, 1, &[0]);
    extra.push(0);
    assert_eq!(
        ProvisioningRecord::decode(&qcat(6, &extra)).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        ProvisioningRecord::decode(&qcat(7, &provisioning_body(1, 1, 1, &[0]))).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    // Zero operation identity is corrupt in a persisted record.
    let mut zero_op = provisioning_body(1, 1, 1, &[0]);
    zero_op[24..40].fill(0);
    assert_eq!(
        ProvisioningRecord::decode(&qcat(6, &zero_op)).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    // Oversized input is rejected before parsing.
    let oversized = vec![0u8; MAX_RECORD_BYTES + 1];
    assert_eq!(
        ProvisioningRecord::decode(&oversized).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    // A checksum mutation is corruption.
    let mut flipped = good.clone();
    let last = flipped.len() - 1;
    flipped[last] ^= 0xff;
    assert_eq!(
        ProvisioningRecord::decode(&flipped).unwrap_err(),
        CatalogError::CorruptMetadata
    );
}

#[test]
fn provisioning_record_set_bit_is_monotone() {
    let mut record = ProvisioningRecord::new(
        cid(),
        index(3),
        operation(9),
        SchemaVersion::new(2).unwrap(),
        SCHEMA_SHA,
        routing(17),
    );
    record.set_bit(3).unwrap();
    record.set_bit(9).unwrap();
    let before_snapshot = record.bitmap.clone();
    // Re-setting a bit is a no-op; it never clears any other bit.
    record.set_bit(3).unwrap();
    record.set_bit(9).unwrap();
    assert_eq!(record.bitmap, before_snapshot);
    assert!(record.bit(3).unwrap());
    assert!(record.bit(9).unwrap());
    assert!(!record.bit(0).unwrap());
}

// ---------------------------------------------------------------------------
// Kind 7 — initial grant-allocation domain (I3).
// ---------------------------------------------------------------------------

fn shard(index_value: u64, shard: u32, count: u32) -> LogicalShardId {
    routing(count)
        .shard(cid(), index(index_value), shard)
        .unwrap()
}

#[test]
fn grant_allocation_initial_golden_bytes() {
    let record = GrantAllocation::initial(shard(1, 3, 16));
    let expected = qcat(7, &grant_body(0, 1));
    assert_eq!(record.encode().unwrap(), expected);
    let decoded = GrantAllocation::decode(&expected).unwrap();
    assert_eq!(decoded, record);
    assert_eq!(decoded.recovery_generation, 1);
    assert_eq!(decoded.presence_flags(), 0);
    assert!(decoded.is_empty());
    assert_eq!(decoded.shard, 3);
    // The initial value remains exactly the 37-byte D04-P1 body.
    assert_eq!(decoded.encode().unwrap().len(), 12 + 37 + 32);
}

#[test]
fn grant_allocation_populated_golden_bytes_and_roundtrip() {
    let populated = Populated::valid();
    let expected = qcat(7, &populated.body());
    let record = GrantAllocation::allocated(
        shard(1, 3, 16),
        populated.generation,
        populated.highest_epoch,
        populated.record(),
    );
    assert_eq!(record.encode().unwrap(), expected);
    assert!(!record.is_empty());
    assert_eq!(record.presence_flags(), 3);
    let decoded = GrantAllocation::decode(&expected).unwrap();
    assert_eq!(decoded, record);
    assert_eq!(decoded.encode().unwrap(), expected);
    assert_eq!(decoded.highest_epoch, Some(7));
    let grant = decoded.grant.unwrap();
    assert_eq!(grant.grant_id, populated.grant_id);
    assert_eq!(grant.node, populated.node);
    assert_eq!(grant.incarnation, populated.incarnation);
    assert_eq!(grant.assignment_revision, populated.assignment_revision);
    assert_eq!(grant.schema_version, populated.schema_version);
    assert_eq!(grant.schema_sha, SCHEMA_SHA);
    assert_eq!(grant.routing_shard_count, 16);
    assert_eq!(grant.routing_hash_tag, 1);
    assert_eq!(grant.routing_version, 1);
    // The populated extension keeps the same kind and the 36-byte identity
    // prefix; only the presence flags differ, so a replay after allocation is
    // decodable at the original key.
    let initial = qcat(7, &grant_body(0, 1));
    assert_eq!(&expected[12..12 + 36], &initial[12..12 + 36]);
    assert_eq!(expected[12 + 36], 3);
    assert_eq!(initial[12 + 36], 0);
    assert_eq!(expected[6], 7);
}

#[test]
fn grant_allocation_accepts_the_same_kind_after_allocation() {
    // The allocation transition replaces the value at the one canonical key;
    // the kind, magic and identity prefix do not change, so a provisioning
    // replay decodes the populated record with the same decoder.
    let initial = GrantAllocation::initial(shard(1, 3, 16));
    let initial_bytes = initial.encode().unwrap();
    let populated = Populated::valid();
    let populated_record = GrantAllocation::allocated(
        shard(1, 3, 16),
        populated.generation,
        populated.highest_epoch,
        populated.record(),
    );
    let populated_bytes = populated_record.encode().unwrap();
    assert_eq!(&initial_bytes[..8], &populated_bytes[..8]);
    assert_eq!(initial_bytes[6], 7);
    assert_eq!(populated_bytes[6], 7);
    assert_eq!(
        GrantAllocation::decode(&initial_bytes).unwrap(),
        initial,
        "the initial value remains decodable"
    );
    assert_eq!(
        GrantAllocation::decode(&populated_bytes).unwrap(),
        populated_record,
        "the populated replay value uses the same decoder"
    );
}

#[test]
fn grant_allocation_rejects_reserved_and_noninitial_values() {
    for flags in [1u8, 2, 4, 0xff] {
        let bytes = qcat(7, &grant_body(flags, 1));
        assert_eq!(
            GrantAllocation::decode(&bytes).unwrap_err(),
            CatalogError::CorruptMetadata,
            "flags {flags} must be rejected"
        );
    }
    let zero_generation = qcat(7, &grant_body(0, 0));
    assert_eq!(
        GrantAllocation::decode(&zero_generation).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    // A later-generation empty record is the recovery reset shape; the exact
    // generation-1 initial bytes remain the immutable provisioning value.
    for generation in [2u64, 3, u64::MAX - 1, u64::MAX] {
        let record = GrantAllocation::empty(shard(1, 3, 16), generation);
        let bytes = record.encode().unwrap();
        assert_eq!(GrantAllocation::decode(&bytes).unwrap(), record);
        assert!(record.is_empty());
        assert_eq!(record.recovery_generation, generation);
    }
    assert_eq!(
        GrantAllocation::empty(shard(1, 3, 16), 1).encode().unwrap(),
        qcat(7, &grant_body(0, 1)),
        "the generation-1 empty value is byte-identical to provisioning"
    );
    let mut extra = grant_body(0, 1);
    extra.push(0);
    assert_eq!(
        GrantAllocation::decode(&qcat(7, &extra)).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    let good = qcat(7, &grant_body(0, 1));
    assert_eq!(
        GrantAllocation::decode(&good[..good.len() - 1]).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        GrantAllocation::decode(&qcat(6, &grant_body(0, 1))).unwrap_err(),
        CatalogError::CorruptMetadata
    );
}

#[test]
fn grant_allocation_rejects_malformed_populated_values() {
    // Zero or mismatched high-water/grant identity.
    let mut zero_epoch = Populated::valid();
    zero_epoch.highest_epoch = 0;
    assert_eq!(
        GrantAllocation::decode(&qcat(7, &zero_epoch.body())).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    let mut zero_generation = Populated::valid();
    zero_generation.generation = 0;
    assert_eq!(
        GrantAllocation::decode(&qcat(7, &zero_generation.body())).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    let mut mismatched = Populated::valid();
    mismatched.grant_id[8..].copy_from_slice(&8u64.to_be_bytes());
    assert_eq!(
        GrantAllocation::decode(&qcat(7, &mismatched.body())).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    let mut mismatched_generation = Populated::valid();
    mismatched_generation.grant_id[..8].copy_from_slice(&2u64.to_be_bytes());
    assert_eq!(
        GrantAllocation::decode(&qcat(7, &mismatched_generation.body())).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    // Zero persisted identities.
    for zero in 0..5 {
        let mut value = Populated::valid();
        match zero {
            0 => value.node = 0,
            1 => value.incarnation = 0,
            2 => value.assignment_revision = 0,
            3 => value.schema_version = 0,
            _ => value.grant_id = [0; 16],
        }
        assert_eq!(
            GrantAllocation::decode(&qcat(7, &value.body())).unwrap_err(),
            CatalogError::CorruptMetadata,
            "zero identity {zero}"
        );
    }
    // Invalid/foreign routing and an out-of-range shard ordinal.
    for (count, hash, version) in [
        (16u32, 2u16, 1u64),
        (16, 1, 2),
        (0, 1, 1),
        (1025, 1, 1),
        (2, 1, 1),
    ] {
        let mut value = Populated::valid();
        value.shard_count = count;
        value.routing_hash_tag = hash;
        value.routing_version = version;
        assert!(
            GrantAllocation::decode(&qcat(7, &value.body())).is_err(),
            "routing {count}/{hash}/{version} must be rejected"
        );
    }
    // Truncated, trailing and noncanonical frames.
    let good = qcat(7, &Populated::valid().body());
    for cut in [0, 1, 7, 8, 12, 36, 37, good.len() - 33, good.len() - 1] {
        assert_eq!(
            GrantAllocation::decode(&good[..cut]).unwrap_err(),
            CatalogError::CorruptMetadata,
            "cut={cut}"
        );
    }
    let mut trailing = Populated::valid().body();
    trailing.push(0);
    assert_eq!(
        GrantAllocation::decode(&qcat(7, &trailing)).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    let mut flipped = good.clone();
    let last = flipped.len() - 1;
    flipped[last] ^= 0xff;
    assert_eq!(
        GrantAllocation::decode(&flipped).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        GrantAllocation::decode(&qcat(8, &Populated::valid().body())).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        GrantAllocation::decode(&vec![0u8; MAX_RECORD_BYTES + 1]).unwrap_err(),
        CatalogError::CorruptMetadata
    );
}

// ---------------------------------------------------------------------------
// Kind 8 — initial recovery-control domain (I3).
// ---------------------------------------------------------------------------

#[test]
fn recovery_control_initial_golden_bytes() {
    let record = RecoveryControl::initial(shard(1, 3, 16));
    let expected = qcat(8, &recovery_body(1, 1, 0));
    assert_eq!(record.encode().unwrap(), expected);
    let decoded = RecoveryControl::decode(&expected).unwrap();
    assert_eq!(decoded, record);
    assert_eq!(decoded.effective_generation, 1);
    assert_eq!(decoded.phase, 1);
    assert_eq!(decoded.operation_present(), 0);
}

#[test]
fn recovery_control_rejects_reserved_and_noninitial_values() {
    for (generation, phase, present) in [
        (2u64, 1u8, 0u8),
        (0, 1, 0),
        (1, 2, 0),
        (1, 0, 0),
        (1, 3, 0),
        (1, 1, 1),
        (1, 1, 2),
        (1, 1, 0xff),
    ] {
        let bytes = qcat(8, &recovery_body(generation, phase, present));
        assert_eq!(
            RecoveryControl::decode(&bytes).unwrap_err(),
            CatalogError::CorruptMetadata,
            "generation {generation} phase {phase} present {present} must be rejected"
        );
    }
    let mut extra = recovery_body(1, 1, 0);
    extra.push(0);
    assert_eq!(
        RecoveryControl::decode(&qcat(8, &extra)).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    let good = qcat(8, &recovery_body(1, 1, 0));
    assert_eq!(
        RecoveryControl::decode(&good[..good.len() - 1]).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        RecoveryControl::decode(&qcat(7, &recovery_body(1, 1, 0))).unwrap_err(),
        CatalogError::CorruptMetadata
    );
}

fn recovery_pair(source: u64, target: u64) -> [u8; 16] {
    let mut pair = [0u8; 16];
    pair[..8].copy_from_slice(&source.to_be_bytes());
    pair[8..].copy_from_slice(&target.to_be_bytes());
    pair
}

fn recovery_body_with_operation(
    generation: u64,
    phase: u8,
    operation: Option<[u8; 16]>,
) -> Vec<u8> {
    let mut body = recovery_body(generation, phase, u8::from(operation.is_some()));
    if let Some(operation) = operation {
        body.extend_from_slice(&operation);
    }
    body
}

#[test]
fn recovery_control_operational_phases_and_pairs_round_trip() {
    let shard = shard(1, 3, 16);
    let one_to_two = recovery_pair(1, 2);
    let four_to_five = recovery_pair(4, 5);
    for (generation, phase, pair) in [
        (1, 2, one_to_two),
        (2, 3, one_to_two),
        (2, 4, one_to_two),
        (2, 1, one_to_two),
        (5, 1, four_to_five),
    ] {
        let expected = recovery_body_with_operation(generation, phase, Some(pair));
        let record = RecoveryControl::decode(&qcat(8, &expected)).unwrap();
        assert_eq!(record.effective_generation, generation);
        assert_eq!(record.phase, phase);
        assert_eq!(record.operation(), Some(pair));
        assert_eq!(record.operation_present(), 1);
        assert_eq!(record.encode().unwrap(), qcat(8, &expected));
        assert_eq!(
            RecoveryControl::operational(shard, phase, pair).unwrap(),
            record
        );
    }
    // The exact 38-byte generation-1 initial body stays byte-identical.
    let initial = RecoveryControl::initial(shard);
    assert_eq!(initial.encode().unwrap().len(), 12 + 38 + 32);
    assert_eq!(initial.operation(), None);
    assert_eq!(initial.operation_present(), 0);
}

#[test]
fn recovery_control_rejects_malformed_operational_shapes() {
    let one_to_two = recovery_pair(1, 2);
    let shard = shard(1, 3, 16);
    for (generation, phase, pair) in [
        // FENCING stores the source; later phases store the target.
        (2, 2, one_to_two),
        (1, 3, one_to_two),
        (1, 4, one_to_two),
        (3, 1, one_to_two),
        (5, 3, one_to_two),
        // Zero, skipped and overflowing pairs are never valid.
        (1, 2, recovery_pair(0, 1)),
        (1, 2, recovery_pair(1, 3)),
        (u64::MAX, 2, recovery_pair(u64::MAX, 0)),
    ] {
        let bytes = qcat(
            8,
            &recovery_body_with_operation(generation, phase, Some(pair)),
        );
        assert_eq!(
            RecoveryControl::decode(&bytes).unwrap_err(),
            CatalogError::CorruptMetadata,
            "generation {generation} phase {phase} must reject an inconsistent pair"
        );
        if pair != one_to_two {
            assert!(
                RecoveryControl::operational(shard, phase, pair).is_err(),
                "the typed constructor must reject an invalid pair"
            );
        }
    }
    for phase in [0u8, 5, 0xff] {
        let bytes = qcat(8, &recovery_body_with_operation(2, phase, Some(one_to_two)));
        assert_eq!(
            RecoveryControl::decode(&bytes).unwrap_err(),
            CatalogError::CorruptMetadata
        );
    }
    let mut trailing = recovery_body_with_operation(2, 3, Some(one_to_two));
    trailing.push(0);
    assert_eq!(
        RecoveryControl::decode(&qcat(8, &trailing)).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        RecoveryControl::decode(&qcat(
            8,
            &recovery_body_with_operation(2, 3, Some(one_to_two)),
        ))
        .unwrap()
        .operation_present(),
        1
    );
    // Unknown presence tags and truncated operation bytes fail closed.
    for present in [2u8, 0xff] {
        let bytes = qcat(8, &recovery_body(2, 3, present));
        assert_eq!(
            RecoveryControl::decode(&bytes).unwrap_err(),
            CatalogError::CorruptMetadata
        );
    }
    let mut truncated = recovery_body(2, 3, 1);
    truncated.extend_from_slice(&one_to_two[..15]);
    assert_eq!(
        RecoveryControl::decode(&qcat(8, &truncated)).unwrap_err(),
        CatalogError::CorruptMetadata
    );
}

#[test]
fn receipt_lifecycle_pairs_admit_only_the_authorized_transitions() {
    use super::codec::ReceiptRecord;
    use super::types::command_tag;

    let base = ReceiptRecord {
        cluster_id: cid(),
        operation_id: OperationId::from_bytes([0x31; 16]).unwrap(),
        command_kind: command_tag::BEGIN_PROVISIONING,
        command_sha: SCHEMA_SHA,
        catalog_version: super::types::CatalogVersion::new(2),
        index_id: index(1),
        resulting_name: super::types::IndexName::new("alpha").unwrap(),
        resulting_lifecycle: IndexLifecycle::Provisioning,
        resulting_schema_version: SchemaVersion::INITIAL,
        resulting_schema_sha: SCHEMA_SHA,
    };
    let bytes = base.encode().unwrap();
    assert_eq!(ReceiptRecord::decode(&bytes).unwrap(), base);

    for (kind, lifecycle, ok) in [
        (
            command_tag::BEGIN_PROVISIONING,
            IndexLifecycle::Provisioning,
            true,
        ),
        (
            command_tag::BEGIN_PROVISIONING,
            IndexLifecycle::Creating,
            false,
        ),
        (
            command_tag::BEGIN_PROVISIONING,
            IndexLifecycle::Provisioned,
            false,
        ),
        (
            command_tag::FINISH_PROVISIONING,
            IndexLifecycle::Provisioned,
            true,
        ),
        (
            command_tag::FINISH_PROVISIONING,
            IndexLifecycle::Provisioning,
            false,
        ),
        // Rename is legal in every placement-valid lifecycle.
        (command_tag::RENAME, IndexLifecycle::Creating, true),
        (command_tag::RENAME, IndexLifecycle::Provisioning, true),
        (command_tag::RENAME, IndexLifecycle::Provisioned, true),
        (command_tag::RENAME, IndexLifecycle::Active, true),
        (command_tag::RENAME, IndexLifecycle::Deleted, false),
        // Activate pairs only with Active.
        (command_tag::ACTIVATE, IndexLifecycle::Active, true),
        (command_tag::ACTIVATE, IndexLifecycle::Provisioned, false),
        (command_tag::ACTIVATE, IndexLifecycle::Provisioning, false),
        (command_tag::ACTIVATE, IndexLifecycle::Creating, false),
        // Every old tag keeps its original lifecycle pairing and never
        // acquires Active.
        (command_tag::CREATE, IndexLifecycle::Active, false),
        (command_tag::REPLACE_SCHEMA, IndexLifecycle::Active, false),
        (
            command_tag::BEGIN_DELETE_UNPROVISIONED,
            IndexLifecycle::Active,
            false,
        ),
        (
            command_tag::FINISH_DELETE_UNPROVISIONED,
            IndexLifecycle::Active,
            false,
        ),
        (
            command_tag::BEGIN_PROVISIONING,
            IndexLifecycle::Active,
            false,
        ),
        (
            command_tag::FINISH_PROVISIONING,
            IndexLifecycle::Active,
            false,
        ),
        // Old receipts keep exactly their historical pairing.
        (command_tag::CREATE, IndexLifecycle::Creating, true),
        (command_tag::CREATE, IndexLifecycle::Provisioning, false),
        (command_tag::REPLACE_SCHEMA, IndexLifecycle::Creating, true),
        (
            command_tag::REPLACE_SCHEMA,
            IndexLifecycle::Provisioned,
            false,
        ),
        (
            command_tag::BEGIN_DELETE_UNPROVISIONED,
            IndexLifecycle::DeletingUnprovisioned,
            true,
        ),
        (
            command_tag::BEGIN_DELETE_UNPROVISIONED,
            IndexLifecycle::Provisioned,
            false,
        ),
        (
            command_tag::FINISH_DELETE_UNPROVISIONED,
            IndexLifecycle::Deleted,
            true,
        ),
        (
            command_tag::FINISH_DELETE_UNPROVISIONED,
            IndexLifecycle::Provisioning,
            false,
        ),
        (9, IndexLifecycle::Provisioning, false),
    ] {
        let record = ReceiptRecord {
            command_kind: kind,
            resulting_lifecycle: lifecycle,
            ..base.clone()
        };
        assert_eq!(
            record.encode().is_ok(),
            ok,
            "kind {kind} lifecycle {lifecycle} expected ok={ok}"
        );
    }
}

fn raw_index_body(lifecycle: u8, entry_version: u64) -> Vec<u8> {
    let name = b"alpha";
    let mut body = Vec::new();
    body.extend_from_slice(&CID_BYTES);
    body.extend_from_slice(&1u64.to_be_bytes());
    body.push(u8::try_from(name.len()).unwrap());
    body.extend_from_slice(name);
    body.push(lifecycle);
    body.extend_from_slice(&entry_version.to_be_bytes());
    body.extend_from_slice(&1u64.to_be_bytes());
    body.extend_from_slice(&SCHEMA_SHA);
    body.extend_from_slice(&16u32.to_be_bytes());
    body.extend_from_slice(&1u16.to_be_bytes());
    body.extend_from_slice(&1u64.to_be_bytes());
    body
}

#[allow(clippy::too_many_arguments)]
fn raw_receipt_body(
    operation: u8,
    command_kind: u8,
    catalog_version: u64,
    index: u64,
    name: &str,
    lifecycle: u8,
    schema_version: u64,
) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&CID_BYTES);
    body.extend_from_slice(&[operation; 16]);
    body.push(command_kind);
    body.extend_from_slice(&SCHEMA_SHA);
    body.extend_from_slice(&catalog_version.to_be_bytes());
    body.extend_from_slice(&index.to_be_bytes());
    body.push(u8::try_from(name.len()).unwrap());
    body.extend_from_slice(name.as_bytes());
    body.push(lifecycle);
    body.extend_from_slice(&schema_version.to_be_bytes());
    body.extend_from_slice(&SCHEMA_SHA);
    body
}

#[test]
fn active_index_and_receipt_golden_bytes_preserve_format_one() {
    use super::codec::{IndexRecord, ReceiptRecord};
    use super::types::{IndexName, command_tag};

    // Hand-assembled kind-2 body with lifecycle tag 6.
    let active_bytes = qcat(2, &raw_index_body(6, 2));
    let active = IndexRecord {
        cluster_id: cid(),
        index_id: index(1),
        name: IndexName::new("alpha").unwrap(),
        lifecycle: IndexLifecycle::Active,
        entry_version: EntryVersion::new(2).unwrap(),
        schema_version: SchemaVersion::INITIAL,
        schema_sha: SCHEMA_SHA,
        routing: routing(16),
    };
    assert_eq!(active.encode().unwrap(), active_bytes);
    let decoded = IndexRecord::decode(&active_bytes).unwrap();
    assert_eq!(decoded, active);
    assert_eq!(decoded.encode().unwrap(), active_bytes);

    // Legacy tags 1..5 keep their exact bytes and round-trip unchanged.
    for tag in 1u8..=5 {
        let bytes = qcat(2, &raw_index_body(tag, 2));
        let record = IndexRecord::decode(&bytes).unwrap();
        assert_eq!(record.lifecycle.tag(), tag);
        assert_eq!(record.encode().unwrap(), bytes);
    }

    // Unknown lifecycle tags, truncations and checksum corruption fail closed.
    for tag in [0u8, 7, 255] {
        let bytes = qcat(2, &raw_index_body(tag, 2));
        assert_eq!(
            IndexRecord::decode(&bytes).unwrap_err(),
            CatalogError::CorruptMetadata
        );
    }
    for cut in 0..active_bytes.len() {
        assert!(
            IndexRecord::decode(&active_bytes[..cut]).is_err(),
            "cut={cut}"
        );
    }
    let mut corrupt = active_bytes.clone();
    let last = corrupt.len() - 1;
    corrupt[last] ^= 0xff;
    assert_eq!(
        IndexRecord::decode(&corrupt).unwrap_err(),
        CatalogError::CorruptMetadata
    );

    // Hand-assembled kind-5 Activate receipt: `(8, Active)` is the only new
    // accepted pair and preserves every historical field independently.
    let active_receipt_bytes = qcat(5, &raw_receipt_body(0x31, 8, 9, 1, "alpha", 6, 1));
    let active_receipt = ReceiptRecord {
        cluster_id: cid(),
        operation_id: OperationId::from_bytes([0x31; 16]).unwrap(),
        command_kind: command_tag::ACTIVATE,
        command_sha: SCHEMA_SHA,
        catalog_version: super::types::CatalogVersion::new(9),
        index_id: index(1),
        resulting_name: IndexName::new("alpha").unwrap(),
        resulting_lifecycle: IndexLifecycle::Active,
        resulting_schema_version: SchemaVersion::INITIAL,
        resulting_schema_sha: SCHEMA_SHA,
    };
    assert_eq!(active_receipt.encode().unwrap(), active_receipt_bytes);
    let decoded = ReceiptRecord::decode(&active_receipt_bytes).unwrap();
    assert_eq!(decoded, active_receipt);
    assert_eq!(decoded.resulting_lifecycle, IndexLifecycle::Active);
    assert_eq!(decoded.resulting_name.as_str(), "alpha");
    assert_eq!(decoded.resulting_schema_version, SchemaVersion::INITIAL);
    assert_eq!(decoded.resulting_schema_sha, SCHEMA_SHA);

    // Every old receipt tag keeps its exact bytes and historical lifecycle.
    for (tag, lifecycle, tag_value) in [
        (1u8, IndexLifecycle::Creating, 1u8),
        (2, IndexLifecycle::Provisioned, 5),
        (3, IndexLifecycle::Creating, 1),
        (4, IndexLifecycle::DeletingUnprovisioned, 2),
        (5, IndexLifecycle::Deleted, 3),
        (6, IndexLifecycle::Provisioning, 4),
        (7, IndexLifecycle::Provisioned, 5),
    ] {
        let bytes = qcat(5, &raw_receipt_body(0x31, tag, 9, 1, "alpha", tag_value, 1));
        let record = ReceiptRecord::decode(&bytes).unwrap();
        assert_eq!(record.command_kind, tag);
        assert_eq!(record.resulting_lifecycle, lifecycle);
        assert_eq!(record.encode().unwrap(), bytes);
    }

    // Illegal pairs fail decode (and encode): Activate+Provisioned, old tags
    // with Active, and unknown receipt/lifecycle tags.
    let illegal = [
        raw_receipt_body(0x31, command_tag::ACTIVATE, 9, 1, "alpha", 5, 1),
        raw_receipt_body(0x31, command_tag::CREATE, 9, 1, "alpha", 6, 1),
        raw_receipt_body(0x31, command_tag::REPLACE_SCHEMA, 9, 1, "alpha", 6, 1),
        raw_receipt_body(
            0x31,
            command_tag::BEGIN_DELETE_UNPROVISIONED,
            9,
            1,
            "alpha",
            6,
            1,
        ),
        raw_receipt_body(
            0x31,
            command_tag::FINISH_DELETE_UNPROVISIONED,
            9,
            1,
            "alpha",
            6,
            1,
        ),
        raw_receipt_body(0x31, command_tag::BEGIN_PROVISIONING, 9, 1, "alpha", 6, 1),
        raw_receipt_body(0x31, command_tag::FINISH_PROVISIONING, 9, 1, "alpha", 6, 1),
        raw_receipt_body(0x31, command_tag::ACTIVATE, 9, 1, "alpha", 0, 1),
        raw_receipt_body(0x31, command_tag::ACTIVATE, 9, 1, "alpha", 7, 1),
        raw_receipt_body(0x31, command_tag::CREATE, 9, 1, "alpha", 255, 1),
        raw_receipt_body(0x31, 9, 9, 1, "alpha", 4, 1),
    ];
    for body in illegal {
        let bytes = qcat(5, &body);
        assert_eq!(
            ReceiptRecord::decode(&bytes).unwrap_err(),
            CatalogError::CorruptMetadata
        );
    }
    assert_eq!(
        ReceiptRecord {
            command_kind: command_tag::ACTIVATE,
            resulting_lifecycle: IndexLifecycle::Provisioned,
            ..active_receipt.clone()
        }
        .encode()
        .unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        ReceiptRecord {
            command_kind: command_tag::CREATE,
            resulting_lifecycle: IndexLifecycle::Active,
            ..active_receipt.clone()
        }
        .encode()
        .unwrap_err(),
        CatalogError::CorruptMetadata
    );
    let mut corrupt_receipt = active_receipt_bytes.clone();
    let last = corrupt_receipt.len() - 1;
    corrupt_receipt[last] ^= 0xff;
    assert_eq!(
        ReceiptRecord::decode(&corrupt_receipt).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    for cut in 0..active_receipt_bytes.len() {
        assert!(
            ReceiptRecord::decode(&active_receipt_bytes[..cut]).is_err(),
            "cut={cut}"
        );
    }
}

#[test]
fn activate_digest_is_canonical_and_bounded() {
    use super::store::activate_digest;
    use super::types::command_tag;

    let operation = OperationId::from_bytes([0x41; 16]).unwrap();
    let provisioning = ProvisioningOperationId::from_bytes([0x42; 16]).unwrap();
    let actual = activate_digest(cid(), operation, index(7), provisioning);

    let mut body = Vec::new();
    body.extend_from_slice(b"quervant-catalog-command-v1\0");
    body.extend_from_slice(&CID_BYTES);
    body.extend_from_slice(operation.as_bytes());
    body.push(command_tag::ACTIVATE);
    body.extend_from_slice(&7u64.to_be_bytes());
    body.extend_from_slice(provisioning.as_bytes());
    let mut hasher = Sha256::new();
    hasher.update(&body);
    let mut expected = [0u8; 32];
    expected.copy_from_slice(&hasher.finalize());
    assert_eq!(actual, expected);
    assert_eq!(
        body.len(),
        b"quervant-catalog-command-v1\0".len() + 16 + 16 + 1 + 8 + 16
    );
    assert_ne!(
        actual,
        activate_digest(cid(), operation, index(8), provisioning)
    );
    assert_ne!(
        actual,
        activate_digest(
            cid(),
            operation,
            index(7),
            ProvisioningOperationId::new(operation)
        )
    );
}

#[test]
fn production_sources_produce_active_only_through_activation_plan() {
    use std::path::Path;

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                let name = path.file_name().unwrap().to_string_lossy();
                if name != "tests" {
                    walk(&path, out);
                }
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let name = path.file_name().unwrap().to_string_lossy();
                if name != "tests.rs" && !name.ends_with("_tests.rs") {
                    out.push(path);
                }
            }
        }
    }
    walk(&root, &mut files);
    assert!(!files.is_empty());
    for path in files {
        let text = std::fs::read_to_string(&path).unwrap();
        let production = text.split("#[cfg(test)]").next().unwrap_or(&text);
        if path.ends_with("catalog/store.rs") {
            assert!(!production.contains("Command::Activate"));
            assert_eq!(
                production
                    .lines()
                    .filter(|line| line.trim() == "lifecycle: IndexLifecycle::Active,")
                    .count(),
                1,
                "the narrow activation plan is the sole Active producer"
            );
            assert_eq!(
                production
                    .lines()
                    .filter(|line| line.trim() == "resulting_lifecycle: IndexLifecycle::Active,")
                    .count(),
                1
            );
            assert_eq!(
                production
                    .lines()
                    .filter(|line| line.trim() == "command_kind: command_tag::ACTIVATE,")
                    .count(),
                1
            );
        } else {
            assert!(
                !production.contains("lifecycle: IndexLifecycle::Active"),
                "production source must not construct Active outside activation plan: {}",
                path.display()
            );
            assert!(
                !production.contains("resulting_lifecycle: IndexLifecycle::Active"),
                "production source must not construct an Active receipt outside activation plan: {}",
                path.display()
            );
            assert!(
                !production.contains("command_kind: command_tag::ACTIVATE"),
                "production source must not construct an Activate receipt outside activation plan: {}",
                path.display()
            );
        }
        if production.contains("IndexLifecycle::Active") {
            assert!(
                path.ends_with("catalog/types.rs")
                    || path.ends_with("catalog/codec.rs")
                    || path.ends_with("catalog/store.rs")
                    || path.ends_with("catalog/selection.rs")
                    || path.ends_with("catalog/mod.rs")
                    || path.ends_with("control/activation.rs")
                    || path.ends_with("control/backend.rs")
                    || path.ends_with("control/driver.rs")
                    || path.ends_with("control/store.rs")
                    || path.ends_with("local/writer.rs"),
                "unexpected production Active consumer: {}",
                path.display()
            );
        }
    }
}

#[test]
fn entry_version_is_nonzero() {
    assert_eq!(
        EntryVersion::new(0).unwrap_err(),
        CatalogError::InvalidInput
    );
    assert_eq!(EntryVersion::new(7).unwrap().get(), 7);
}
