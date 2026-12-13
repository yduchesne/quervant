//! QENR codec, key grammar and roster tests.
//!
//! Expected record bytes are assembled independently with `sha2`; the
//! production encoder is never used as its own oracle.

use sha2::{Digest, Sha256};

use crate::catalog::ClusterId;
use crate::control::{ControlError, Incarnation, NodeId};
use crate::service::ServiceRole;

use super::*;

const CLUSTER: [u8; 16] = [0x21; 16];
const NATIVE: u64 = 0x0102_0304_0506_0708;
const FINGERPRINT: [u8; 32] = [0xab; 32];

fn cluster() -> ClusterId {
    ClusterId::from_bytes(CLUSTER).unwrap()
}

fn node(value: u64) -> NodeId {
    NodeId::new(value).unwrap()
}

fn incarnation(value: u64) -> Incarnation {
    Incarnation::new(value).unwrap()
}

fn entry(principal: &str, fingerprint: [u8; 32]) -> EnrollmentEntry {
    EnrollmentEntry::new(
        principal,
        fingerprint,
        node(7),
        incarnation(3),
        ServiceRole::SearchNode,
    )
    .unwrap()
}

fn record() -> BindingRecord {
    BindingRecord {
        principal: b"writer-1".to_vec(),
        fingerprint: FINGERPRINT,
        node: node(7),
        incarnation: incarnation(3),
        role: ServiceRole::SearchNode,
    }
}

/// Independently assemble one canonical QENR frame.
fn qenr(kind: u8, body_tail: &[u8]) -> Vec<u8> {
    let mut frame = b"QENR".to_vec();
    frame.extend_from_slice(&1u16.to_be_bytes());
    frame.push(kind);
    frame.push(0);
    let mut body = CLUSTER.to_vec();
    body.extend_from_slice(&NATIVE.to_be_bytes());
    body.extend_from_slice(body_tail);
    frame.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
    frame.extend_from_slice(&body);
    let mut hasher = Sha256::new();
    hasher.update(b"quervant-enrollment-record-v1\0");
    hasher.update(&frame);
    frame.extend_from_slice(&hasher.finalize());
    frame
}

fn binding_body() -> Vec<u8> {
    let mut body = vec![8u8];
    body.extend_from_slice(b"writer-1");
    body.extend_from_slice(&FINGERPRINT);
    body.extend_from_slice(&7u64.to_be_bytes());
    body.extend_from_slice(&3u64.to_be_bytes());
    body.push(4);
    body
}

fn resign(frame: &[u8]) -> Vec<u8> {
    let len = frame.len() - 32;
    let mut out = frame[..len].to_vec();
    let mut hasher = Sha256::new();
    hasher.update(b"quervant-enrollment-record-v1\0");
    hasher.update(&out);
    out.extend_from_slice(&hasher.finalize());
    out
}

#[test]
fn qenr_count_matches_an_independent_frame() {
    let expected = qenr(1, &0u32.to_be_bytes());
    let encoded = encode_count(&CLUSTER, NATIVE, 0).unwrap();
    assert_eq!(encoded, expected);
    assert_eq!(decode_count(&encoded, &CLUSTER, NATIVE), Ok(0));

    let max = encode_count(&CLUSTER, NATIVE, MAX_ENROLMENTS).unwrap();
    assert_eq!(decode_count(&max, &CLUSTER, NATIVE), Ok(MAX_ENROLMENTS));
    assert!(encode_count(&CLUSTER, NATIVE, MAX_ENROLMENTS + 1).is_err());
}

#[test]
fn qenr_binding_and_denial_match_independent_frames() {
    let body = binding_body();
    assert_eq!(
        encode_binding(&CLUSTER, NATIVE, &record()).unwrap(),
        qenr(2, &body)
    );
    assert_eq!(
        encode_denial(&CLUSTER, NATIVE, &record()).unwrap(),
        qenr(3, &body)
    );
    let decoded = decode_binding(&qenr(2, &body), &CLUSTER, NATIVE).unwrap();
    assert_eq!(decoded, record());
    assert_eq!(
        decode_denial(&qenr(3, &body), &CLUSTER, NATIVE),
        Ok(record())
    );
    // A denial is never accepted where a binding is required, and vice versa.
    assert_eq!(
        decode_binding(&qenr(3, &body), &CLUSTER, NATIVE),
        Err(ControlError::CorruptMetadata)
    );
    assert_eq!(
        decode_denial(&qenr(2, &body), &CLUSTER, NATIVE),
        Err(ControlError::CorruptMetadata)
    );
}

#[test]
fn qenr_decode_rejects_noncanonical_or_foreign_bytes() {
    let bytes = qenr(1, &0u32.to_be_bytes());
    // Wrong magic.
    let mut bad = bytes.clone();
    bad[0] = b'X';
    assert_eq!(
        decode_count(&bad, &CLUSTER, NATIVE),
        Err(ControlError::CorruptMetadata)
    );
    // Unsupported future format is reported only after framing is proven.
    let mut reformatted = bytes.clone();
    reformatted[4..6].copy_from_slice(&2u16.to_be_bytes());
    reformatted = resign(&reformatted);
    assert_eq!(
        decode_count(&reformatted, &CLUSTER, NATIVE),
        Err(ControlError::UnsupportedFormat)
    );
    // Nonzero reserved byte.
    let mut reserved = bytes.clone();
    reserved[7] = 1;
    reserved = resign(&reserved);
    assert_eq!(
        decode_count(&reserved, &CLUSTER, NATIVE),
        Err(ControlError::CorruptMetadata)
    );
    // Foreign logical/native cluster identity.
    assert_eq!(
        decode_count(&bytes, &[0x22; 16], NATIVE),
        Err(ControlError::WrongCluster)
    );
    assert_eq!(
        decode_count(&bytes, &CLUSTER, NATIVE ^ 1),
        Err(ControlError::WrongCluster)
    );
    // Trailing byte.
    let mut trailing = bytes.clone();
    trailing[8..12].copy_from_slice(&5u32.to_be_bytes());
    trailing.insert(12 + 28, 0);
    trailing = resign(&trailing);
    assert_eq!(
        decode_count(&trailing, &CLUSTER, NATIVE),
        Err(ControlError::CorruptMetadata)
    );
    // Truncated checksum.
    assert_eq!(
        decode_count(&bytes[..bytes.len() - 1], &CLUSTER, NATIVE),
        Err(ControlError::CorruptMetadata)
    );
    // Non-canonical high count (65_537) is corruption, never repaired.
    let overflow = qenr(1, &(MAX_ENROLMENTS + 1).to_be_bytes());
    assert_eq!(
        decode_count(&overflow, &CLUSTER, NATIVE),
        Err(ControlError::CorruptMetadata)
    );
}

#[test]
fn qenr_binding_rejects_invalid_identities_and_role() {
    // Zero fingerprint.
    let mut bad = record();
    bad.fingerprint = [0u8; 32];
    assert_eq!(
        encode_binding(&CLUSTER, NATIVE, &bad),
        Err(ControlError::CorruptMetadata)
    );
    // Empty principal.
    let mut bad = record();
    bad.principal.clear();
    assert_eq!(
        encode_binding(&CLUSTER, NATIVE, &bad),
        Err(ControlError::CorruptMetadata)
    );
    // Non-SearchNode role tag is corruption at decode.
    let mut body = binding_body();
    *body.last_mut().unwrap() = 1;
    assert_eq!(
        decode_binding(&qenr(2, &body), &CLUSTER, NATIVE),
        Err(ControlError::CorruptMetadata)
    );
    // Non-canonical principal length.
    let mut body = binding_body();
    body[0] = 7;
    assert_eq!(
        decode_binding(&qenr(2, &body), &CLUSTER, NATIVE),
        Err(ControlError::CorruptMetadata)
    );
    // Zero node/incarnation.
    let mut body = binding_body();
    let start = 1 + 8 + 32;
    body[start..start + 8].copy_from_slice(&0u64.to_be_bytes());
    assert_eq!(
        decode_binding(&qenr(2, &body), &CLUSTER, NATIVE),
        Err(ControlError::CorruptMetadata)
    );
}

#[test]
fn canonical_keys_are_exact_and_lowercase() {
    let principal = b"writer-1";
    let hex: String = principal.iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(
        String::from_utf8(count_key(&CLUSTER)).unwrap(),
        format!("/quervant/v1/enrollment/{}/count", "21".repeat(16))
    );
    assert_eq!(
        String::from_utf8(principal_key(&CLUSTER, principal).unwrap()).unwrap(),
        format!(
            "/quervant/v1/enrollment/{}/principal/{hex}",
            "21".repeat(16)
        )
    );
    assert_eq!(
        String::from_utf8(leaf_key(&CLUSTER, &FINGERPRINT)).unwrap(),
        format!(
            "/quervant/v1/enrollment/{}/leaf/{}",
            "21".repeat(16),
            "ab".repeat(32)
        )
    );
    assert_eq!(
        String::from_utf8(node_key(&CLUSTER, node(7), incarnation(3))).unwrap(),
        format!(
            "/quervant/v1/enrollment/{}/node/0000000000000007/0000000000000003",
            "21".repeat(16)
        )
    );
    assert_eq!(
        String::from_utf8(denial_key(&CLUSTER, node(7), incarnation(3))).unwrap(),
        format!(
            "/quervant/v1/enrollment/{}/revoked/00000000000000070000000000000003",
            "21".repeat(16)
        )
    );

    assert_eq!(
        classify_enrollment_key(&count_key(&CLUSTER), &CLUSTER),
        Ok(EnrollmentKey::Count)
    );
    assert_eq!(
        classify_enrollment_key(&principal_key(&CLUSTER, principal).unwrap(), &CLUSTER),
        Ok(EnrollmentKey::Principal(principal.to_vec()))
    );
    assert_eq!(
        classify_enrollment_key(&leaf_key(&CLUSTER, &FINGERPRINT), &CLUSTER),
        Ok(EnrollmentKey::Leaf(FINGERPRINT))
    );
    assert_eq!(
        classify_enrollment_key(&node_key(&CLUSTER, node(7), incarnation(3)), &CLUSTER),
        Ok(EnrollmentKey::Node(node(7), incarnation(3)))
    );
    assert_eq!(
        classify_enrollment_key(&denial_key(&CLUSTER, node(7), incarnation(3)), &CLUSTER),
        Ok(EnrollmentKey::Denial(node(7), incarnation(3)))
    );
}

#[test]
fn canonical_keys_reject_foreign_or_noncanonical_fields() {
    let prefix = String::from_utf8(prefix(&CLUSTER)).unwrap();
    for key in [
        format!("/quervant/v1/enrollment/{}/Count", "21".repeat(16)),
        format!("/quervant/v1/enrollment/{}/principal/", "21".repeat(16)),
        format!("/quervant/v1/enrollment/{}/principal/AB", "21".repeat(16)),
        format!("/quervant/v1/enrollment/{}/principal/00", "21".repeat(16)),
        format!("/quervant/v1/enrollment/{}/leaf/00", "21".repeat(16)),
        format!(
            "/quervant/v1/enrollment/{}/leaf/{}",
            "21".repeat(16),
            "AB".repeat(32)
        ),
        format!("/quervant/v1/enrollment/{}/node/7/3", "21".repeat(16)),
        format!(
            "/quervant/v1/enrollment/{}/node/0000000000000007",
            "21".repeat(16)
        ),
        format!(
            "/quervant/v1/enrollment/{}/node/0000000000000007/0000000000000000",
            "21".repeat(16)
        ),
        format!("/quervant/v1/enrollment/{}/revoked/00", "21".repeat(16)),
        format!("/quervant/v1/enrollment/{}/unknown", "21".repeat(16)),
    ] {
        assert!(
            classify_enrollment_key(key.as_bytes(), &CLUSTER).is_err(),
            "must reject {key}"
        );
    }
    assert!(prefix.contains("/quervant/v1/enrollment/"));
    // A 64-byte principal is admitted; 65 bytes is not.
    assert!(principal_key(&CLUSTER, &[b'a'; 64]).is_ok());
    assert_eq!(
        principal_key(&CLUSTER, &[b'a'; 65]),
        Err(ControlError::CorruptMetadata)
    );
    // A foreign cluster prefix is never accepted.
    let foreign = node_key(&[0x22; 16], node(7), incarnation(3));
    assert!(classify_enrollment_key(&foreign, &CLUSTER).is_err());
}

#[test]
fn roster_enforces_unique_identity_and_search_node_role() {
    let roster = EnrollmentRoster::new(cluster(), NATIVE, vec![entry("writer-1", FINGERPRINT)])
        .expect("roster");
    assert_eq!(roster.cluster_id(), cluster());
    assert_eq!(roster.native(), NATIVE);
    assert_eq!(roster.entries().len(), 1);
    assert!(roster.find_node(node(7), incarnation(3)).is_some());
    assert!(roster.find_principal("writer-1").is_some());
    assert!(roster.find_principal("other").is_none());
    assert!(roster.find_node(node(8), incarnation(3)).is_none());

    // Duplicate fingerprint.
    let mut other = EnrollmentEntry::new(
        "writer-2",
        FINGERPRINT,
        node(8),
        incarnation(1),
        ServiceRole::SearchNode,
    )
    .unwrap();
    assert_eq!(
        EnrollmentRoster::new(
            cluster(),
            NATIVE,
            vec![entry("writer-1", FINGERPRINT), other.clone()]
        )
        .err(),
        Some(ControlError::InvalidInput)
    );
    // Duplicate principal.
    other = EnrollmentEntry::new(
        "writer-1",
        [0xcd; 32],
        node(8),
        incarnation(1),
        ServiceRole::SearchNode,
    )
    .unwrap();
    assert_eq!(
        EnrollmentRoster::new(
            cluster(),
            NATIVE,
            vec![entry("writer-1", FINGERPRINT), other.clone()]
        )
        .err(),
        Some(ControlError::InvalidInput)
    );
    // Duplicate node/incarnation.
    other = EnrollmentEntry::new(
        "writer-3",
        [0xcd; 32],
        node(7),
        incarnation(3),
        ServiceRole::SearchNode,
    )
    .unwrap();
    assert_eq!(
        EnrollmentRoster::new(
            cluster(),
            NATIVE,
            vec![entry("writer-1", FINGERPRINT), other]
        )
        .err(),
        Some(ControlError::InvalidInput)
    );
    // Zero native identity.
    assert_eq!(
        EnrollmentRoster::new(cluster(), 0, vec![]).err(),
        Some(ControlError::InvalidInput)
    );
}

#[test]
fn roster_rejects_other_roles_and_invalid_entries() {
    assert_eq!(
        EnrollmentEntry::new(
            "coordinator",
            FINGERPRINT,
            node(1),
            incarnation(1),
            ServiceRole::Coordinator
        )
        .err(),
        Some(ControlError::InvalidInput)
    );
    assert_eq!(
        EnrollmentEntry::new(
            "writer",
            [0u8; 32],
            node(1),
            incarnation(1),
            ServiceRole::SearchNode
        )
        .err(),
        Some(ControlError::InvalidInput)
    );
    assert_eq!(
        EnrollmentEntry::new(
            "bad principal",
            FINGERPRINT,
            node(1),
            incarnation(1),
            ServiceRole::SearchNode
        )
        .err(),
        Some(ControlError::InvalidInput)
    );
    // The 64-peer D01 limit is enforced.
    let mut many = Vec::new();
    for index in 0..65u64 {
        let mut fingerprint = [0u8; 32];
        fingerprint[0] = u8::try_from(index + 1).unwrap();
        many.push(
            EnrollmentEntry::new(
                format!("writer-{index}"),
                fingerprint,
                node(index + 1),
                incarnation(1),
                ServiceRole::SearchNode,
            )
            .unwrap(),
        );
    }
    assert_eq!(
        EnrollmentRoster::new(cluster(), NATIVE, many).err(),
        Some(ControlError::LimitExceeded)
    );
}
