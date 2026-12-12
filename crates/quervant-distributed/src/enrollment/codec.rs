//! Canonical QENR v1 record codec.
//!
//! ```text
//! magic            [u8;4] = b"QENR"
//! format_version   u16 BE = 1
//! record_kind      u8
//! reserved         u8     = 0
//! body_len         u32 BE
//! body             exactly body_len bytes
//! checksum         [u8;32] = SHA256(b"quervant-enrollment-record-v1\0" || magic..body)
//! ```
//!
//! Body common fields are the logical cluster `[u8;16]` and native etcd cluster
//! `u64`. The count record then carries a checked `u32` in `0..=65_536`; binding
//! and denial records carry the exact principal bytes, leaf fingerprint, node,
//! incarnation and the D01 `SearchNode` role tag. Decoding requires canonical
//! re-encodable bytes with no trailing data.

use sha2::{Digest, Sha256};

use crate::control::{ControlError, ControlResult, Incarnation, NodeId};
use crate::service::{PeerBinding, ServiceRole};

use super::roster::MAX_ENROLLMENT_PRINCIPAL_BYTES;

/// Maximum admitted durable bindings, including every historical incarnation.
pub const MAX_ENROLMENTS: u32 = 65_536;
/// Maximum encoded QENR record size.
pub const MAX_ENROLLMENT_RECORD_BYTES: usize = 512;

/// Fixed envelope kind tags.
pub(crate) const KIND_COUNT: u8 = 1;
pub(crate) const KIND_BINDING: u8 = 2;
pub(crate) const KIND_DENIAL: u8 = 3;

const MAGIC: [u8; 4] = *b"QENR";
const FORMAT: u16 = 1;
const HEADER_BYTES: usize = 12;
const CHECKSUM_BYTES: usize = 32;
const OVERHEAD: usize = HEADER_BYTES + CHECKSUM_BYTES;
const DOMAIN: &[u8] = b"quervant-enrollment-record-v1\0";

#[derive(Default)]
struct Writer {
    bytes: Vec<u8>,
}

impl Writer {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(capacity),
        }
    }

    fn u8(&mut self, value: u8) {
        self.bytes.push(value);
    }

    fn u32(&mut self, value: u32) {
        self.bytes.extend_from_slice(&value.to_be_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.bytes.extend_from_slice(&value.to_be_bytes());
    }

    fn raw(&mut self, value: &[u8]) {
        self.bytes.extend_from_slice(value);
    }

    fn common(&mut self, cluster: &[u8; 16], native: u64) {
        self.raw(cluster);
        self.u64(native);
    }

    fn finish(self, kind: u8) -> ControlResult<Vec<u8>> {
        let body_len =
            u32::try_from(self.bytes.len()).map_err(|_| ControlError::CorruptMetadata)?;
        let mut frame = Vec::with_capacity(OVERHEAD + self.bytes.len());
        frame.extend_from_slice(&MAGIC);
        frame.extend_from_slice(&FORMAT.to_be_bytes());
        frame.push(kind);
        frame.push(0);
        frame.extend_from_slice(&body_len.to_be_bytes());
        frame.extend_from_slice(&self.bytes);
        let mut hasher = Sha256::new();
        hasher.update(DOMAIN);
        hasher.update(&frame);
        frame.extend_from_slice(&hasher.finalize());
        if frame.len() > MAX_ENROLLMENT_RECORD_BYTES {
            return Err(ControlError::LimitExceeded);
        }
        Ok(frame)
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len() - self.position
    }

    fn take(&mut self, count: usize) -> ControlResult<&'a [u8]> {
        let end = self
            .position
            .checked_add(count)
            .ok_or(ControlError::CorruptMetadata)?;
        if end > self.bytes.len() {
            return Err(ControlError::CorruptMetadata);
        }
        let slice = &self.bytes[self.position..end];
        self.position = end;
        Ok(slice)
    }

    fn u8(&mut self) -> ControlResult<u8> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> ControlResult<u32> {
        let raw = self.take(4)?;
        Ok(u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]))
    }

    fn u64(&mut self) -> ControlResult<u64> {
        let raw = self.take(8)?;
        let mut array = [0u8; 8];
        array.copy_from_slice(raw);
        Ok(u64::from_be_bytes(array))
    }

    fn array<const N: usize>(&mut self) -> ControlResult<[u8; N]> {
        let raw = self.take(N)?;
        let mut array = [0u8; N];
        array.copy_from_slice(raw);
        Ok(array)
    }
}

/// One validated binding or denial record (they share one body layout).
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct BindingRecord {
    pub(crate) principal: Vec<u8>,
    pub(crate) fingerprint: [u8; 32],
    pub(crate) node: NodeId,
    pub(crate) incarnation: Incarnation,
    pub(crate) role: ServiceRole,
}

impl std::fmt::Debug for BindingRecord {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BindingRecord")
            .field("principal", &"<redacted>")
            .field("fingerprint", &"<redacted>")
            .field("node", &self.node)
            .field("incarnation", &self.incarnation)
            .finish()
    }
}

/// Validate the envelope and return the body for one expected kind.
fn parse_envelope<'a>(
    bytes: &'a [u8],
    expected_kind: u8,
    cluster: &[u8; 16],
    native: u64,
) -> ControlResult<&'a [u8]> {
    if bytes.len() < OVERHEAD || bytes.len() > MAX_ENROLLMENT_RECORD_BYTES {
        return Err(ControlError::CorruptMetadata);
    }
    if bytes[..4] != MAGIC {
        return Err(ControlError::CorruptMetadata);
    }
    let body_len = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    if usize::try_from(body_len).ok() != Some(bytes.len() - OVERHEAD) {
        return Err(ControlError::CorruptMetadata);
    }
    let (signed, checksum) = bytes.split_at(bytes.len() - CHECKSUM_BYTES);
    let mut hasher = Sha256::new();
    hasher.update(DOMAIN);
    hasher.update(signed);
    if hasher.finalize().as_slice() != checksum {
        return Err(ControlError::CorruptMetadata);
    }
    let format = u16::from_be_bytes([bytes[4], bytes[5]]);
    if format != FORMAT {
        return Err(ControlError::UnsupportedFormat);
    }
    if bytes[7] != 0 || bytes[6] != expected_kind {
        return Err(ControlError::CorruptMetadata);
    }
    let body = &bytes[HEADER_BYTES..bytes.len() - CHECKSUM_BYTES];
    let mut reader = Reader::new(body);
    let found_cluster = reader.array::<16>()?;
    let found_native = reader.u64()?;
    if found_native == 0 || found_cluster == [0u8; 16] {
        return Err(ControlError::CorruptMetadata);
    }
    if found_cluster != *cluster || found_native != native {
        return Err(ControlError::WrongCluster);
    }
    Ok(body)
}

/// Encode one canonical count record.
pub(crate) fn encode_count(cluster: &[u8; 16], native: u64, count: u32) -> ControlResult<Vec<u8>> {
    if count > MAX_ENROLMENTS {
        return Err(ControlError::LimitExceeded);
    }
    let mut writer = Writer::with_capacity(24 + 4);
    writer.common(cluster, native);
    writer.u32(count);
    writer.finish(KIND_COUNT)
}

/// Decode one canonical count record.
pub(crate) fn decode_count(bytes: &[u8], cluster: &[u8; 16], native: u64) -> ControlResult<u32> {
    let body = parse_envelope(bytes, KIND_COUNT, cluster, native)?;
    if body.len() != 24 + 4 {
        return Err(ControlError::CorruptMetadata);
    }
    let mut reader = Reader::new(body);
    let _ = reader.array::<16>()?;
    let _ = reader.u64()?;
    let count = reader.u32()?;
    if count > MAX_ENROLMENTS || reader.remaining() != 0 {
        return Err(ControlError::CorruptMetadata);
    }
    if encode_count(cluster, native, count)? != bytes {
        return Err(ControlError::CorruptMetadata);
    }
    Ok(count)
}

fn encode_binding_body(
    kind: u8,
    cluster: &[u8; 16],
    native: u64,
    record: &BindingRecord,
) -> ControlResult<Vec<u8>> {
    if !super::roster::principal_bytes_are_valid(&record.principal)
        || record.role != ServiceRole::SearchNode
        || record.fingerprint == [0u8; 32]
    {
        return Err(ControlError::CorruptMetadata);
    }
    let mut writer = Writer::with_capacity(24 + 1 + record.principal.len() + 32 + 8 + 8 + 1);
    writer.common(cluster, native);
    writer.u8(u8::try_from(record.principal.len()).map_err(|_| ControlError::CorruptMetadata)?);
    writer.raw(&record.principal);
    writer.raw(&record.fingerprint);
    writer.u64(record.node.get());
    writer.u64(record.incarnation.get());
    writer.u8(u8::try_from(record.role.as_u32()).map_err(|_| ControlError::CorruptMetadata)?);
    writer.finish(kind)
}

/// Encode one canonical binding record.
pub(crate) fn encode_binding(
    cluster: &[u8; 16],
    native: u64,
    record: &BindingRecord,
) -> ControlResult<Vec<u8>> {
    encode_binding_body(KIND_BINDING, cluster, native, record)
}

/// Encode one canonical denial record.
pub(crate) fn encode_denial(
    cluster: &[u8; 16],
    native: u64,
    record: &BindingRecord,
) -> ControlResult<Vec<u8>> {
    encode_binding_body(KIND_DENIAL, cluster, native, record)
}

fn decode_binding_body(
    bytes: &[u8],
    kind: u8,
    cluster: &[u8; 16],
    native: u64,
) -> ControlResult<BindingRecord> {
    let body = parse_envelope(bytes, kind, cluster, native)?;
    let mut reader = Reader::new(body);
    let _ = reader.array::<16>()?;
    let _ = reader.u64()?;
    let principal_len = usize::from(reader.u8()?);
    if principal_len == 0 || principal_len > MAX_ENROLLMENT_PRINCIPAL_BYTES {
        return Err(ControlError::CorruptMetadata);
    }
    let principal = reader.take(principal_len)?.to_vec();
    let fingerprint = reader.array::<32>()?;
    let node = NodeId::new(reader.u64()?).map_err(|_| ControlError::CorruptMetadata)?;
    let incarnation = Incarnation::decode(reader.u64()?)?;
    let tag = reader.u8()?;
    if reader.remaining() != 0 {
        return Err(ControlError::CorruptMetadata);
    }
    let role = ServiceRole::from_u32(u32::from(tag)).ok_or(ControlError::CorruptMetadata)?;
    if role != ServiceRole::SearchNode {
        return Err(ControlError::CorruptMetadata);
    }
    let principal_text =
        std::str::from_utf8(&principal).map_err(|_| ControlError::CorruptMetadata)?;
    PeerBinding::new(fingerprint, principal_text, role)
        .map_err(|_| ControlError::CorruptMetadata)?;
    let record = BindingRecord {
        principal,
        fingerprint,
        node,
        incarnation,
        role,
    };
    let canonical = match kind {
        KIND_BINDING => encode_binding(cluster, native, &record)?,
        KIND_DENIAL => encode_denial(cluster, native, &record)?,
        _ => return Err(ControlError::CorruptMetadata),
    };
    if canonical != bytes {
        return Err(ControlError::CorruptMetadata);
    }
    Ok(record)
}

/// Decode one canonical binding record.
pub(crate) fn decode_binding(
    bytes: &[u8],
    cluster: &[u8; 16],
    native: u64,
) -> ControlResult<BindingRecord> {
    decode_binding_body(bytes, KIND_BINDING, cluster, native)
}

/// Decode one canonical denial record.
pub(crate) fn decode_denial(
    bytes: &[u8],
    cluster: &[u8; 16],
    native: u64,
) -> ControlResult<BindingRecord> {
    decode_binding_body(bytes, KIND_DENIAL, cluster, native)
}
