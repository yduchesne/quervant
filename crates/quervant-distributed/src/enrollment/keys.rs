//! Canonical D05 enrolment key layout (QENR v1).
//!
//! Every key lives under `/quervant/v1/enrollment/<cluster32>/`. The cluster
//! component is the lowercase hex logical cluster identity, and every identity
//! component is exact lowercase hex with a fixed width. No key allocates,
//! normalizes or accepts an ambiguous spelling.

use crate::catalog::ClusterId;
use crate::control::{ControlError, ControlResult, Incarnation, NodeId};

/// The fixed QENR namespace prefix.
const ENROLLMENT_ROOT: &[u8] = b"/quervant/v1/enrollment/";

/// Maximum encoded QENR value bytes.
pub(crate) const MAX_ENROLLMENT_VALUE_BYTES: usize = 512;
/// Maximum admitted lifetime binding count.
pub(crate) const MAX_ENROLLMENT_COUNT: u64 = 65_536;
/// Maximum configured peers in the local allowlist.
pub(crate) const MAX_ENROLLMENT_PEERS: usize = 64;
/// Maximum D01 principal bytes.
pub(crate) const MAX_PRINCIPAL_BYTES: usize = 64;

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(char::from_digit(u32::from(byte >> 4), 16).unwrap_or('0'));
        text.push(char::from_digit(u32::from(byte & 0x0f), 16).unwrap_or('0'));
    }
    text
}

fn exact_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2 || !text.is_ascii() {
        return None;
    }
    let mut out = [0u8; N];
    let (chunks, remainder) = text.as_bytes().as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    for (index, chunk) in chunks.iter().enumerate() {
        if chunk[0].is_ascii_uppercase() || chunk[1].is_ascii_uppercase() {
            return None;
        }
        let high = char::from(chunk[0]).to_digit(16)?;
        let low = char::from(chunk[1]).to_digit(16)?;
        out[index] = u8::try_from(high * 16 + low).ok()?;
    }
    Some(out)
}

fn exact_principal_hex(text: &str) -> Option<Vec<u8>> {
    if text.is_empty() || !text.is_ascii() || !text.len().is_multiple_of(2) {
        return None;
    }
    let (chunks, remainder) = text.as_bytes().as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(chunks.len());
    for chunk in chunks {
        if chunk[0].is_ascii_uppercase() || chunk[1].is_ascii_uppercase() {
            return None;
        }
        let high = char::from(chunk[0]).to_digit(16)?;
        let low = char::from(chunk[1]).to_digit(16)?;
        out.push(u8::try_from(high * 16 + low).ok()?);
    }
    if out.len() > MAX_PRINCIPAL_BYTES {
        return None;
    }
    Some(out)
}

fn valid_principal(bytes: &[u8]) -> bool {
    !bytes.is_empty()
        && bytes.len() <= MAX_PRINCIPAL_BYTES
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

fn parse_numeric(text: &str) -> Option<u64> {
    let bytes = exact_hex::<8>(text)?;
    let value = u64::from_be_bytes(bytes);
    (value != 0).then_some(value)
}

/// The canonical namespace prefix for one logical cluster.
pub(crate) fn enrollment_prefix(cluster: ClusterId) -> Vec<u8> {
    let mut key = ENROLLMENT_ROOT.to_vec();
    key.extend_from_slice(cluster.to_string().as_bytes());
    key.push(b'/');
    key
}

/// The shared lifetime counter key.
pub(crate) fn count_key(cluster: ClusterId) -> Vec<u8> {
    let mut key = enrollment_prefix(cluster);
    key.extend_from_slice(b"count");
    key
}

/// The principal reverse index key.
pub(crate) fn principal_key(cluster: ClusterId, principal: &[u8]) -> Vec<u8> {
    let mut key = enrollment_prefix(cluster);
    key.extend_from_slice(b"principal/");
    key.extend_from_slice(hex(principal).as_bytes());
    key
}

/// The leaf-fingerprint reverse index key.
pub(crate) fn leaf_key(cluster: ClusterId, fingerprint: &[u8; 32]) -> Vec<u8> {
    let mut key = enrollment_prefix(cluster);
    key.extend_from_slice(b"leaf/");
    key.extend_from_slice(hex(fingerprint).as_bytes());
    key
}

/// The node/incarnation reverse index key.
pub(crate) fn node_key(cluster: ClusterId, node: NodeId, incarnation: Incarnation) -> Vec<u8> {
    let mut key = enrollment_prefix(cluster);
    key.extend_from_slice(b"node/");
    key.extend_from_slice(format!("{node}").as_bytes());
    key.push(b'/');
    key.extend_from_slice(format!("{:016x}", incarnation.get()).as_bytes());
    key
}

/// The permanent revocation (denial) key.
pub(crate) fn revoked_key(cluster: ClusterId, principal: &[u8]) -> Vec<u8> {
    let mut key = enrollment_prefix(cluster);
    key.extend_from_slice(b"revoked/");
    key.extend_from_slice(hex(principal).as_bytes());
    key
}

/// One classified canonical enrolment key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EnrollmentKey {
    /// The shared lifetime counter.
    Count,
    /// The principal reverse index.
    Principal,
    /// The leaf-fingerprint reverse index.
    Leaf,
    /// The node/incarnation reverse index.
    Node {
        node: NodeId,
        incarnation: Incarnation,
    },
    /// The permanent denial record.
    Revoked,
}

/// Classify one exact enrolment key, rejecting foreign clusters and any
/// non-canonical spelling.
pub(crate) fn classify(key: &[u8], cluster: ClusterId) -> ControlResult<EnrollmentKey> {
    let prefix = enrollment_prefix(cluster);
    let rest = key
        .strip_prefix(prefix.as_slice())
        .ok_or(ControlError::CorruptMetadata)?;
    if rest == b"count" {
        return Ok(EnrollmentKey::Count);
    }
    if let Some(text) = rest.strip_prefix(b"principal/") {
        let text = std::str::from_utf8(text).map_err(|_| ControlError::CorruptMetadata)?;
        let bytes = exact_principal_hex(text).ok_or(ControlError::CorruptMetadata)?;
        if !valid_principal(&bytes) {
            return Err(ControlError::CorruptMetadata);
        }
        return Ok(EnrollmentKey::Principal);
    }
    if let Some(text) = rest.strip_prefix(b"leaf/") {
        let text = std::str::from_utf8(text).map_err(|_| ControlError::CorruptMetadata)?;
        let bytes = exact_hex::<32>(text).ok_or(ControlError::CorruptMetadata)?;
        if bytes.iter().all(|byte| *byte == 0) {
            return Err(ControlError::CorruptMetadata);
        }
        return Ok(EnrollmentKey::Leaf);
    }
    if let Some(text) = rest.strip_prefix(b"node/") {
        let text = std::str::from_utf8(text).map_err(|_| ControlError::CorruptMetadata)?;
        let (node, incarnation) = text.split_once('/').ok_or(ControlError::CorruptMetadata)?;
        let node_id = NodeId::parse(node).map_err(|_| ControlError::CorruptMetadata)?;
        let incarnation =
            Incarnation::new(parse_numeric(incarnation).ok_or(ControlError::CorruptMetadata)?)
                .map_err(|_| ControlError::CorruptMetadata)?;
        return Ok(EnrollmentKey::Node {
            node: node_id,
            incarnation,
        });
    }
    if let Some(text) = rest.strip_prefix(b"revoked/") {
        let text = std::str::from_utf8(text).map_err(|_| ControlError::CorruptMetadata)?;
        let bytes = exact_principal_hex(text).ok_or(ControlError::CorruptMetadata)?;
        if !valid_principal(&bytes) {
            return Err(ControlError::CorruptMetadata);
        }
        return Ok(EnrollmentKey::Revoked);
    }
    Err(ControlError::CorruptMetadata)
}
