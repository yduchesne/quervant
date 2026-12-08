//! D04-P1 catalog record codec tests (I1, I2, I3 record layer).
//!
//! Every expected byte string here is assembled independently field by field
//! (never by calling the production encoder first) and wrapped in the QCAT
//! envelope with a locally computed SHA-256. The production encoder must match
//! those bytes exactly and the decoder must then reproduce the same value.

use sha2::{Digest, Sha256};

use super::codec::{
    GrantAllocation, MAX_RECORD_BYTES, ProvisioningRecord, RecoveryControl, provisioning_bitmap_len,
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
    ] {
        assert_eq!(lifecycle.tag(), tag);
        assert_eq!(IndexLifecycle::from_tag(tag).unwrap(), lifecycle);
    }
    for tag in [0u8, 6, 7, 255] {
        assert_eq!(
            IndexLifecycle::from_tag(tag).unwrap_err(),
            CatalogError::CorruptMetadata
        );
    }
    assert_eq!(IndexLifecycle::Creating.to_string(), "Creating");
    assert_eq!(IndexLifecycle::Provisioning.to_string(), "Provisioning");
    assert_eq!(IndexLifecycle::Provisioned.to_string(), "Provisioned");

    for lifecycle in [
        IndexLifecycle::Creating,
        IndexLifecycle::Provisioning,
        IndexLifecycle::Provisioned,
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
    assert_eq!(decoded.presence_flags, 0);
    assert_eq!(decoded.shard, 3);
    // Both highest epoch and latest grant are explicitly established absent:
    // no other value is encodable.
    assert!(record.encode().is_ok());
}

#[test]
fn grant_allocation_rejects_reserved_and_noninitial_values() {
    for flags in [1u8, 2, 3, 4, 0xff] {
        let bytes = qcat(7, &grant_body(flags, 1));
        assert_eq!(
            GrantAllocation::decode(&bytes).unwrap_err(),
            CatalogError::CorruptMetadata,
            "flags {flags} must be rejected in D04-P1"
        );
    }
    for generation in [0u64, 2, u64::MAX] {
        let bytes = qcat(7, &grant_body(0, generation));
        assert_eq!(
            GrantAllocation::decode(&bytes).unwrap_err(),
            CatalogError::CorruptMetadata
        );
    }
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
    assert_eq!(decoded.operation_present, 0);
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
        (command_tag::RENAME, IndexLifecycle::Deleted, false),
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

#[test]
fn entry_version_is_nonzero() {
    assert_eq!(
        EntryVersion::new(0).unwrap_err(),
        CatalogError::InvalidInput
    );
    assert_eq!(EntryVersion::new(7).unwrap().get(), 7);
}
