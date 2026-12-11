//! QENR v1 canonical enrolment records.
//!
//! One envelope per record kind: a 12-byte header (magic, version, kind,
//! reserved, body length), a canonical big-endian body and a domain-separated
//! SHA-256 checksum trailer. Decoding verifies the envelope, the checksum, the
//! configured cluster/native identity, the structural identity rules and the
//! exact canonical re-encoding before returning a value.

use sha2::{Digest, Sha256};

use crate::catalog::ClusterId;
use crate::control::{ControlError, ControlResult, Incarnation, NodeId};

use crate::service::ServiceRole;

use super::keys::{MAX_ENROLLMENT_COUNT, MAX_ENROLLMENT_VALUE_BYTES, MAX_PRINCIPAL_BYTES};

/// Envelope magic.
const MAGIC: [u8; 4] = *b"QENR";
/// Supported envelope version.
const FORMAT: u16 = 1;
/// Lifetime counter record.
pub(crate) const KIND_COUNT: u8 = 1;
/// Binding record (stored identically under all three reverse indexes).
pub(crate) const KIND_BINDING: u8 = 2;
/// Denial record.
pub(crate) const KIND_DENIAL: u8 = 3;
const HEADER_BYTES: usize = 12;
const CHECKSUM_BYTES: usize = 32;
const OVERHEAD: usize = HEADER_BYTES + CHECKSUM_BYTES;
const DOMAIN: &[u8] = b"quervant-enrollment-record-v1\0";

/// One immutable binding tuple: both cluster identities, node, incarnation,
/// role, D01 principal bytes and leaf fingerprint.
#[derive(Clone, PartialEq, Eq)]
pub struct EnrollmentBinding {
    cluster: ClusterId,
    native: u64,
    node: NodeId,
    incarnation: Incarnation,
    role: ServiceRole,
    principal: String,
    fingerprint: [u8; 32],
}

impl std::fmt::Debug for EnrollmentBinding {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("EnrollmentBinding")
            .field("cluster_id", &self.cluster)
            .field("native", &self.native)
            .field("node", &self.node)
            .field("incarnation", &self.incarnation)
            .field("role", &self.role)
            .field("principal", &"<redacted>")
            .field("fingerprint", &"<redacted>")
            .finish()
    }
}

impl EnrollmentBinding {
    /// Build a binding. Only the SearchNode role is admitted.
    pub fn new(
        cluster: ClusterId,
        native: u64,
        node: NodeId,
        incarnation: Incarnation,
        role: ServiceRole,
        principal: impl Into<String>,
        fingerprint: [u8; 32],
    ) -> ControlResult<Self> {
        let principal = principal.into();
        validate_common(cluster, native)?;
        validate_binding_fields(node, incarnation, role, &principal, &fingerprint)?;
        Ok(Self {
            cluster,
            native,
            node,
            incarnation,
            role,
            principal,
            fingerprint,
        })
    }

    /// The exact logical cluster.
    #[must_use]
    pub const fn cluster_id(&self) -> ClusterId {
        self.cluster
    }

    /// The exact native etcd cluster id.
    #[must_use]
    pub const fn native(&self) -> u64 {
        self.native
    }

    /// The bound node.
    #[must_use]
    pub const fn node(&self) -> NodeId {
        self.node
    }

    /// The bound incarnation.
    #[must_use]
    pub const fn incarnation(&self) -> Incarnation {
        self.incarnation
    }

    /// The bound service role (always [`ServiceRole::SearchNode`]).
    #[must_use]
    pub const fn role(&self) -> ServiceRole {
        self.role
    }

    /// The D01 principal identifier.
    #[must_use]
    pub fn principal_id(&self) -> &str {
        &self.principal
    }

    /// The D01 principal bytes.
    #[must_use]
    pub fn principal_bytes(&self) -> &[u8] {
        self.principal.as_bytes()
    }

    /// The SHA-256 leaf fingerprint.
    #[must_use]
    pub const fn fingerprint(&self) -> &[u8; 32] {
        &self.fingerprint
    }

    /// Whether this binding describes exactly the same tuple as `other`.
    #[must_use]
    pub fn is_same(&self, other: &Self) -> bool {
        self == other
    }
}

fn validate_common(cluster: ClusterId, native: u64) -> ControlResult<()> {
    if native == 0 || cluster.as_bytes().iter().all(|byte| *byte == 0) {
        return Err(ControlError::InvalidInput);
    }
    Ok(())
}

fn validate_binding_fields(
    node: NodeId,
    incarnation: Incarnation,
    role: ServiceRole,
    principal: &str,
    fingerprint: &[u8; 32],
) -> ControlResult<()> {
    if role != ServiceRole::SearchNode {
        return Err(ControlError::InvalidInput);
    }
    if node.get() == 0 || incarnation.get() == 0 {
        return Err(ControlError::InvalidInput);
    }
    let bytes = principal.as_bytes();
    if bytes.is_empty()
        || bytes.len() > MAX_PRINCIPAL_BYTES
        || !bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
    {
        return Err(ControlError::InvalidInput);
    }
    if fingerprint.iter().all(|byte| *byte == 0) {
        return Err(ControlError::InvalidInput);
    }
    Ok(())
}

#[derive(Default)]
struct Writer {
    bytes: Vec<u8>,
}

impl Writer {
    fn new() -> Self {
        Self::default()
    }

    fn u8(&mut self, value: u8) {
        self.bytes.push(value);
    }

    fn u64(&mut self, value: u64) {
        self.bytes.extend_from_slice(&value.to_be_bytes());
    }

    fn raw(&mut self, value: &[u8]) {
        self.bytes.extend_from_slice(value);
    }

    fn finish(self, kind: u8) -> Vec<u8> {
        let body_len = u32::try_from(self.bytes.len()).unwrap_or(u32::MAX);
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
        frame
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

fn parse_envelope(bytes: &[u8], expected_kind: u8) -> ControlResult<&[u8]> {
    if bytes.len() < OVERHEAD || bytes.len() > MAX_ENROLLMENT_VALUE_BYTES {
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
    Ok(&bytes[HEADER_BYTES..bytes.len() - CHECKSUM_BYTES])
}

fn write_common(writer: &mut Writer, cluster: ClusterId, native: u64) {
    writer.raw(cluster.as_bytes());
    writer.u64(native);
}

fn read_common(reader: &mut Reader<'_>, cluster: ClusterId, native: u64) -> ControlResult<()> {
    let found_cluster = reader.array::<16>()?;
    let found_native = reader.u64()?;
    if found_cluster == [0u8; 16] || found_native == 0 {
        return Err(ControlError::CorruptMetadata);
    }
    if found_cluster != *cluster.as_bytes() || found_native != native {
        return Err(ControlError::WrongCluster);
    }
    Ok(())
}

/// Encode the canonical zero/lifetime counter.
pub(crate) fn encode_count(cluster: ClusterId, native: u64, count: u64) -> ControlResult<Vec<u8>> {
    validate_common(cluster, native)?;
    if count > MAX_ENROLLMENT_COUNT {
        return Err(ControlError::LimitExceeded);
    }
    let mut writer = Writer::new();
    write_common(&mut writer, cluster, native);
    writer.u64(count);
    Ok(writer.finish(KIND_COUNT))
}

/// Decode a canonical lifetime counter.
pub(crate) fn decode_count(bytes: &[u8], cluster: ClusterId, native: u64) -> ControlResult<u64> {
    let body = parse_envelope(bytes, KIND_COUNT)?;
    let mut reader = Reader::new(body);
    read_common(&mut reader, cluster, native)?;
    let count = reader.u64()?;
    if reader.remaining() != 0 || count > MAX_ENROLLMENT_COUNT {
        return Err(ControlError::CorruptMetadata);
    }
    if encode_count(cluster, native, count)? != bytes {
        return Err(ControlError::CorruptMetadata);
    }
    Ok(count)
}

fn write_binding_body(writer: &mut Writer, binding: &EnrollmentBinding) {
    write_common(writer, binding.cluster, binding.native);
    writer.u64(binding.node.get());
    writer.u64(binding.incarnation.get());
    writer.u8(u8::try_from(binding.role.as_u32()).unwrap_or(0));
    writer.u8(u8::try_from(binding.principal.len()).unwrap_or(0));
    writer.raw(binding.principal.as_bytes());
    writer.raw(&binding.fingerprint);
}

fn encode_binding_kind(binding: &EnrollmentBinding, kind: u8) -> ControlResult<Vec<u8>> {
    validate_common(binding.cluster, binding.native)?;
    validate_binding_fields(
        binding.node,
        binding.incarnation,
        binding.role,
        &binding.principal,
        &binding.fingerprint,
    )?;
    let mut writer = Writer::new();
    write_binding_body(&mut writer, binding);
    let bytes = writer.finish(kind);
    if bytes.len() > MAX_ENROLLMENT_VALUE_BYTES {
        return Err(ControlError::LimitExceeded);
    }
    Ok(bytes)
}

/// Encode one canonical binding record.
pub(crate) fn encode_binding(binding: &EnrollmentBinding) -> ControlResult<Vec<u8>> {
    encode_binding_kind(binding, KIND_BINDING)
}

/// Encode one canonical denial record.
pub(crate) fn encode_denial(binding: &EnrollmentBinding) -> ControlResult<Vec<u8>> {
    encode_binding_kind(binding, KIND_DENIAL)
}

fn decode_binding_kind(
    bytes: &[u8],
    expected_kind: u8,
    cluster: ClusterId,
    native: u64,
) -> ControlResult<EnrollmentBinding> {
    let body = parse_envelope(bytes, expected_kind)?;
    let mut reader = Reader::new(body);
    read_common(&mut reader, cluster, native)?;
    let node = NodeId::new(reader.u64()?).map_err(|_| ControlError::CorruptMetadata)?;
    let incarnation = Incarnation::new(reader.u64()?).map_err(|_| ControlError::CorruptMetadata)?;
    let role_tag = reader.u8()?;
    let role = ServiceRole::from_u32(u32::from(role_tag))
        .filter(|_| role_tag == u8::try_from(ServiceRole::SearchNode.as_u32()).unwrap_or(0))
        .ok_or(ControlError::CorruptMetadata)?;
    let principal_len = usize::from(reader.u8()?);
    if principal_len == 0 || principal_len > MAX_PRINCIPAL_BYTES {
        return Err(ControlError::CorruptMetadata);
    }
    let principal = reader.take(principal_len)?;
    let principal = std::str::from_utf8(principal)
        .map_err(|_| ControlError::CorruptMetadata)?
        .to_owned();
    let fingerprint = reader.array::<32>()?;
    if reader.remaining() != 0 {
        return Err(ControlError::CorruptMetadata);
    }
    let binding = EnrollmentBinding::new(
        cluster,
        native,
        node,
        incarnation,
        role,
        principal,
        fingerprint,
    )
    .map_err(|_| ControlError::CorruptMetadata)?;
    let encoded = encode_binding_kind(&binding, expected_kind)?;
    if encoded != bytes {
        return Err(ControlError::CorruptMetadata);
    }
    Ok(binding)
}

/// Decode one canonical binding record.
pub(crate) fn decode_binding(
    bytes: &[u8],
    cluster: ClusterId,
    native: u64,
) -> ControlResult<EnrollmentBinding> {
    decode_binding_kind(bytes, KIND_BINDING, cluster, native)
}

/// Decode one canonical denial record.
pub(crate) fn decode_denial(
    bytes: &[u8],
    cluster: ClusterId,
    native: u64,
) -> ControlResult<EnrollmentBinding> {
    decode_binding_kind(bytes, KIND_DENIAL, cluster, native)
}
