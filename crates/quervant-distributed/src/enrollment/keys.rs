//! Canonical enrolment key grammar.
//!
//! Every key is derived from validated typed identities and fixed-width
//! lowercase hexadecimal fields. No caller may supply an arbitrary path.

use crate::control::{ControlError, ControlResult, Incarnation, NodeId};

use super::roster::principal_bytes_are_valid;

/// The exact enrolment namespace prefix.
pub const ENROLLMENT_PREFIX: &[u8] = b"/quervant/v1/enrollment/";

fn hex_lower(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn exact_lower_hex(text: &str) -> Option<Vec<u8>> {
    if text.is_empty() || !text.len().is_multiple_of(2) || !text.is_ascii() {
        return None;
    }
    let raw = text.as_bytes();
    let mut out = Vec::with_capacity(text.len() / 2);
    for index in (0..raw.len()).step_by(2) {
        let high = raw[index];
        let low = raw[index + 1];
        if high.is_ascii_uppercase() || low.is_ascii_uppercase() {
            return None;
        }
        let high = (high as char).to_digit(16)?;
        let low = (low as char).to_digit(16)?;
        out.push(u8::try_from((high << 4) | low).ok()?);
    }
    Some(out)
}

fn cluster_hex(cluster: &[u8; 16]) -> String {
    hex_lower(cluster)
}

/// The namespace prefix for one logical cluster.
pub(crate) fn prefix(cluster: &[u8; 16]) -> Vec<u8> {
    let mut key = ENROLLMENT_PREFIX.to_vec();
    key.extend_from_slice(cluster_hex(cluster).as_bytes());
    key.push(b'/');
    key
}

/// The canonical counter key.
pub(crate) fn count_key(cluster: &[u8; 16]) -> Vec<u8> {
    let mut key = prefix(cluster);
    key.extend_from_slice(b"count");
    key
}

fn principal_prefix(cluster: &[u8; 16]) -> Vec<u8> {
    let mut key = prefix(cluster);
    key.extend_from_slice(b"principal/");
    key
}

/// The canonical principal index key.
pub(crate) fn principal_key(cluster: &[u8; 16], principal: &[u8]) -> ControlResult<Vec<u8>> {
    if !principal_bytes_are_valid(principal) {
        return Err(ControlError::CorruptMetadata);
    }
    let mut key = principal_prefix(cluster);
    key.extend_from_slice(hex_lower(principal).as_bytes());
    Ok(key)
}

/// The canonical leaf-fingerprint index key.
pub(crate) fn leaf_key(cluster: &[u8; 16], fingerprint: &[u8; 32]) -> Vec<u8> {
    let mut key = prefix(cluster);
    key.extend_from_slice(b"leaf/");
    key.extend_from_slice(hex_lower(fingerprint).as_bytes());
    key
}

/// The canonical node/incarnation index key.
pub(crate) fn node_key(cluster: &[u8; 16], node: NodeId, incarnation: Incarnation) -> Vec<u8> {
    let mut key = prefix(cluster);
    key.extend_from_slice(format!("node/{node}/{:016x}", incarnation.get()).as_bytes());
    key
}

/// The canonical append-only denial key (`node16 || incarnation16`).
pub(crate) fn denial_key(cluster: &[u8; 16], node: NodeId, incarnation: Incarnation) -> Vec<u8> {
    let mut key = prefix(cluster);
    key.extend_from_slice(b"revoked/");
    key.extend_from_slice(format!("{node}{:016x}", incarnation.get()).as_bytes());
    key
}

/// One exact admitted enrolment key class.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EnrollmentKey {
    Count,
    Principal(Vec<u8>),
    Leaf([u8; 32]),
    Node(NodeId, Incarnation),
    Denial(NodeId, Incarnation),
}

fn parse_fingerprint(text: &str) -> Option<[u8; 32]> {
    let bytes = exact_lower_hex(text)?;
    let array: [u8; 32] = bytes.try_into().ok()?;
    if array == [0u8; 32] {
        return None;
    }
    Some(array)
}

/// Classify one exact enrolment key. Anything else is rejected.
pub(crate) fn classify_enrollment_key(
    key: &[u8],
    cluster: &[u8; 16],
) -> ControlResult<EnrollmentKey> {
    if key == count_key(cluster) {
        return Ok(EnrollmentKey::Count);
    }
    if let Some(rest) = key.strip_prefix(principal_prefix(cluster).as_slice()) {
        let text = std::str::from_utf8(rest).map_err(|_| ControlError::CorruptMetadata)?;
        let principal = exact_lower_hex(text).ok_or(ControlError::CorruptMetadata)?;
        if !principal_bytes_are_valid(&principal) {
            return Err(ControlError::CorruptMetadata);
        }
        return Ok(EnrollmentKey::Principal(principal));
    }
    let mut leaf = prefix(cluster);
    leaf.extend_from_slice(b"leaf/");
    if let Some(rest) = key.strip_prefix(leaf.as_slice()) {
        let text = std::str::from_utf8(rest).map_err(|_| ControlError::CorruptMetadata)?;
        let fingerprint = parse_fingerprint(text).ok_or(ControlError::CorruptMetadata)?;
        return Ok(EnrollmentKey::Leaf(fingerprint));
    }
    let mut node_prefix = prefix(cluster);
    node_prefix.extend_from_slice(b"node/");
    if let Some(rest) = key.strip_prefix(node_prefix.as_slice()) {
        let text = std::str::from_utf8(rest).map_err(|_| ControlError::CorruptMetadata)?;
        let (node, incarnation) = parse_node_pair(text)?;
        return Ok(EnrollmentKey::Node(node, incarnation));
    }
    let mut denial_prefix = prefix(cluster);
    denial_prefix.extend_from_slice(b"revoked/");
    if let Some(rest) = key.strip_prefix(denial_prefix.as_slice()) {
        let text = std::str::from_utf8(rest).map_err(|_| ControlError::CorruptMetadata)?;
        if text.len() != 32 {
            return Err(ControlError::CorruptMetadata);
        }
        let (node, incarnation) = parse_node_pair(&format!("{}/{}", &text[..16], &text[16..]))?;
        return Ok(EnrollmentKey::Denial(node, incarnation));
    }
    Err(ControlError::CorruptMetadata)
}

fn parse_node_pair(text: &str) -> ControlResult<(NodeId, Incarnation)> {
    let (node, incarnation) = text.split_once('/').ok_or(ControlError::CorruptMetadata)?;
    if incarnation.contains('/') {
        return Err(ControlError::CorruptMetadata);
    }
    let node = NodeId::parse(node).map_err(|_| ControlError::CorruptMetadata)?;
    if incarnation.len() != 16 || incarnation.contains('/') {
        return Err(ControlError::CorruptMetadata);
    }
    let mut raw: u64 = 0;
    for ch in incarnation.chars() {
        if ch.is_ascii_uppercase() {
            return Err(ControlError::CorruptMetadata);
        }
        raw = (raw << 4) | u64::from(ch.to_digit(16).ok_or(ControlError::CorruptMetadata)?);
    }
    let incarnation = Incarnation::new(raw).map_err(|_| ControlError::CorruptMetadata)?;
    Ok((node, incarnation))
}
