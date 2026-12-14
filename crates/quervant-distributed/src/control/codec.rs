//! The independent `QCTL` v1 record codec (plan §5.1).
//!
//! One canonical binary envelope per record kind. The D02 `QCAT` codec is
//! untouched. Every frame is bounded, checksum-verified before any count field
//! is trusted, re-encoded and compared byte-for-byte, and structurally
//! validated (order, resource sums, failure-domain anti-affinity, phase/generation
//! relationships) so malformed known bytes fail closed as `CorruptMetadata`.

use sha2::{Digest, Sha256};

use crate::catalog::{IndexId, RoutingTopology, SchemaVersion};

use super::types::{
    Advertisement, AssignmentRevision, ControlError, ControlResult, CoordinatorId, EpochRecord,
    FailureDomain, Incarnation, LeaderRecord, LeadershipTerm, LiveRecord, MAX_FRAME_BYTES,
    MAX_INDEXES, MAX_NODES, MAX_REPORTS, MAX_TOTAL_SHARDS, ManagedRecord, NodeCapacity, NodeId,
    NodeMode, NodeProfile, PlacementPolicy, ProfileRecord, ReaderMode, ReaderRecord, ReaderReport,
    RoleMask, ShardRecord, StateRecord, StoredReport, TermRecord, VERSION_CAP, WriterRecord,
};

/// Envelope magic.
const MAGIC: [u8; 4] = *b"QCTL";
/// Supported envelope format.
const FORMAT: u16 = 1;
/// Fixed envelope kind tags.
pub(crate) const KIND_TERM: u8 = 1;
pub(crate) const KIND_STATE: u8 = 2;
pub(crate) const KIND_LEADER: u8 = 3;
pub(crate) const KIND_EPOCH: u8 = 4;
pub(crate) const KIND_LIVE: u8 = 5;
/// Fixed header (magic + format + kind + reserved + body_len).
const HEADER_BYTES: usize = 12;
/// Fixed checksum trailer.
const CHECKSUM_BYTES: usize = 32;
/// Fixed envelope overhead.
const OVERHEAD: usize = HEADER_BYTES + CHECKSUM_BYTES;
/// Checksum domain separator.
const DOMAIN: &[u8] = b"quervant-control-record-v1\0";

// ---------------------------------------------------------------------------
// Canonical writer.
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Writer {
    bytes: Vec<u8>,
}

impl Writer {
    fn new() -> Self {
        Self { bytes: Vec::new() }
    }

    fn u8(&mut self, value: u8) {
        self.bytes.push(value);
    }

    fn u16(&mut self, value: u16) {
        self.bytes.extend_from_slice(&value.to_be_bytes());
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

// ---------------------------------------------------------------------------
// Checked reader.
// ---------------------------------------------------------------------------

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

    fn u16(&mut self) -> ControlResult<u16> {
        let raw = self.take(2)?;
        Ok(u16::from_be_bytes([raw[0], raw[1]]))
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

/// Validate the envelope and return `(kind, body)`.
///
/// Bounds and checksum are checked before `format`/`reserved`/`kind`, so an
/// unknown future format is reported as [`ControlError::UnsupportedFormat`]
/// only after the framing is proven intact.
fn parse_envelope(bytes: &[u8], expected_kind: u8) -> ControlResult<&[u8]> {
    if bytes.len() < OVERHEAD || bytes.len() > MAX_FRAME_BYTES {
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
    if bytes[7] != 0 {
        return Err(ControlError::CorruptMetadata);
    }
    if bytes[6] != expected_kind {
        return Err(ControlError::CorruptMetadata);
    }
    Ok(&bytes[HEADER_BYTES..bytes.len() - CHECKSUM_BYTES])
}

fn decode_common<'a>(
    reader: &mut Reader<'a>,
    cluster: &[u8; 16],
    native: u64,
    foreign_is_wrong_cluster: bool,
) -> ControlResult<()> {
    let found_cluster = reader.array::<16>()?;
    let found_native = reader.u64()?;
    if found_native == 0 || found_cluster == [0u8; 16] {
        return Err(ControlError::CorruptMetadata);
    }
    if found_cluster != *cluster || found_native != native {
        return Err(if foreign_is_wrong_cluster {
            ControlError::WrongCluster
        } else {
            ControlError::CorruptMetadata
        });
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Term.
// ---------------------------------------------------------------------------

pub(crate) fn encode_term(cluster: &[u8; 16], native: u64, record: TermRecord) -> Vec<u8> {
    let mut writer = Writer::new();
    writer.common(cluster, native);
    writer.u64(record.term);
    writer.finish(KIND_TERM)
}

pub(crate) fn decode_term(
    bytes: &[u8],
    cluster: &[u8; 16],
    native: u64,
) -> ControlResult<TermRecord> {
    let body = parse_envelope(bytes, KIND_TERM)?;
    let mut reader = Reader::new(body);
    decode_common(&mut reader, cluster, native, true)?;
    let raw = reader.u64()?;
    if reader.remaining() != 0 {
        return Err(ControlError::CorruptMetadata);
    }
    // A term of zero is the valid initial counter; capped for successor math.
    if raw > VERSION_CAP {
        return Err(ControlError::CorruptMetadata);
    }
    let record = TermRecord {
        term: if raw == 0 { 0 } else { raw },
    };
    if encode_term(cluster, native, record) != bytes {
        return Err(ControlError::CorruptMetadata);
    }
    Ok(record)
}

// ---------------------------------------------------------------------------
// Leader.
// ---------------------------------------------------------------------------

pub(crate) fn encode_leader(cluster: &[u8; 16], native: u64, record: LeaderRecord) -> Vec<u8> {
    let mut writer = Writer::new();
    writer.common(cluster, native);
    writer.u64(record.term.get());
    writer.u64(record.coordinator_id.get());
    writer.u64(u64::try_from(record.lease_id).unwrap_or(0));
    writer.finish(KIND_LEADER)
}

pub(crate) fn decode_leader(
    bytes: &[u8],
    cluster: &[u8; 16],
    native: u64,
) -> ControlResult<LeaderRecord> {
    let body = parse_envelope(bytes, KIND_LEADER)?;
    let mut reader = Reader::new(body);
    decode_common(&mut reader, cluster, native, false)?;
    let term = LeadershipTerm::decode(reader.u64()?)?;
    let coordinator =
        CoordinatorId::new(reader.u64()?).map_err(|_| ControlError::CorruptMetadata)?;
    let lease = reader.u64()?;
    if reader.remaining() != 0 {
        return Err(ControlError::CorruptMetadata);
    }
    let lease_id = i64::try_from(lease).map_err(|_| ControlError::CorruptMetadata)?;
    if lease_id <= 0 {
        return Err(ControlError::CorruptMetadata);
    }
    let record = LeaderRecord {
        term,
        coordinator_id: coordinator,
        lease_id,
    };
    if encode_leader(cluster, native, record) != bytes {
        return Err(ControlError::CorruptMetadata);
    }
    Ok(record)
}

// ---------------------------------------------------------------------------
// Epoch.
// ---------------------------------------------------------------------------

pub(crate) fn encode_epoch(cluster: &[u8; 16], native: u64, record: EpochRecord) -> Vec<u8> {
    let mut writer = Writer::new();
    writer.common(cluster, native);
    writer.u64(record.node_id.get());
    writer.u64(record.incarnation.get());
    writer.finish(KIND_EPOCH)
}

pub(crate) fn decode_epoch(
    bytes: &[u8],
    cluster: &[u8; 16],
    native: u64,
) -> ControlResult<EpochRecord> {
    let body = parse_envelope(bytes, KIND_EPOCH)?;
    let mut reader = Reader::new(body);
    decode_common(&mut reader, cluster, native, false)?;
    let node = NodeId::new(reader.u64()?).map_err(|_| ControlError::CorruptMetadata)?;
    let incarnation = Incarnation::decode(reader.u64()?)?;
    if reader.remaining() != 0 {
        return Err(ControlError::CorruptMetadata);
    }
    let record = EpochRecord {
        node_id: node,
        incarnation,
    };
    if encode_epoch(cluster, native, record) != bytes {
        return Err(ControlError::CorruptMetadata);
    }
    Ok(record)
}

// ---------------------------------------------------------------------------
// Live.
// ---------------------------------------------------------------------------

pub(crate) fn encode_live(cluster: &[u8; 16], native: u64, record: &LiveRecord) -> Vec<u8> {
    let mut writer = Writer::new();
    writer.common(cluster, native);
    writer.u64(record.node_id.get());
    writer.u64(record.incarnation.get());
    writer.u64(u64::try_from(record.lease_id).unwrap_or(0));
    writer.u64(record.report_seq);
    writer.u8(record.advert.roles().get());
    writer.u16(record.advert.format_major());
    writer.u16(record.advert.format_minor());
    writer.u8(u8::try_from(record.reports.len()).unwrap_or(u8::MAX));
    for report in &record.reports {
        writer.u64(report.index_id.get());
        writer.u32(report.shard);
        writer.u64(report.assignment_rev.get());
        // The phase tag precedes the conditional payload. Tags 1-3 retain the
        // legacy 40-byte generation/digest suffix byte-for-byte; tag 4 has no
        // payload at all, so no zero sentinel is invented.
        let tag = report.report.tag();
        writer.u8(tag);
        if tag != 4 {
            writer.u64(report.report.generation());
            writer.raw(&report.report.manifest_digest());
        }
    }
    writer.finish(KIND_LIVE)
}

fn decode_report(reader: &mut Reader<'_>) -> ControlResult<StoredReport> {
    let index = IndexId::new(reader.u64()?).map_err(|_| ControlError::CorruptMetadata)?;
    let shard = reader.u32()?;
    if shard >= crate::catalog::types::MAX_SHARD_COUNT {
        return Err(ControlError::CorruptMetadata);
    }
    let assignment_rev = AssignmentRevision::decode(reader.u64()?)?;
    let phase = reader.u8()?;
    let report = match phase {
        1 => {
            let generation = reader.u64()?;
            let digest = reader.array::<32>()?;
            if generation != 0 || digest.iter().any(|byte| *byte != 0) {
                return Err(ControlError::CorruptMetadata);
            }
            ReaderReport::Bootstrapping
        }
        2 => {
            let generation = reader.u64()?;
            let digest = reader.array::<32>()?;
            if generation == 0 || digest.iter().all(|byte| *byte == 0) {
                return Err(ControlError::CorruptMetadata);
            }
            ReaderReport::ReportedReady {
                generation,
                manifest_digest: digest,
            }
        }
        3 => {
            let generation = reader.u64()?;
            let digest = reader.array::<32>()?;
            if generation != 0 || digest.iter().any(|byte| *byte != 0) {
                return Err(ControlError::CorruptMetadata);
            }
            ReaderReport::Released
        }
        // Tag 4 carries no payload. Any trailing legacy suffix, unknown tag or
        // noncanonical byte is caught by the remaining-length and re-encode
        // equality checks below.
        4 => ReaderReport::ReportedEmpty,
        _ => return Err(ControlError::CorruptMetadata),
    };
    Ok(StoredReport {
        index_id: index,
        shard,
        assignment_rev,
        report,
    })
}

pub(crate) fn decode_live(
    bytes: &[u8],
    cluster: &[u8; 16],
    native: u64,
) -> ControlResult<LiveRecord> {
    let body = parse_envelope(bytes, KIND_LIVE)?;
    let mut reader = Reader::new(body);
    decode_common(&mut reader, cluster, native, false)?;
    let node_id = NodeId::new(reader.u64()?).map_err(|_| ControlError::CorruptMetadata)?;
    let incarnation = Incarnation::decode(reader.u64()?)?;
    let lease = reader.u64()?;
    let lease_id = i64::try_from(lease).map_err(|_| ControlError::CorruptMetadata)?;
    if lease_id <= 0 {
        return Err(ControlError::CorruptMetadata);
    }
    let report_seq = reader.u64()?;
    if report_seq > VERSION_CAP {
        return Err(ControlError::CorruptMetadata);
    }
    let roles = RoleMask::decode(reader.u8()?)?;
    let format_major = reader.u16()?;
    let format_minor = reader.u16()?;
    if format_major == 0 {
        return Err(ControlError::CorruptMetadata);
    }
    let advert = Advertisement::new(roles, format_major, format_minor)?;
    let count = reader.u8()?;
    if count > MAX_REPORTS {
        return Err(ControlError::CorruptMetadata);
    }
    let mut reports = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        let report = decode_report(&mut reader)?;
        reports.push(report);
    }
    if reader.remaining() != 0 {
        return Err(ControlError::CorruptMetadata);
    }
    // Strict ordering by (index, shard, assignment revision), and at most one
    // report for the same (index, shard) in a live record.
    for window in reports.windows(2) {
        if window[0].order_key() >= window[1].order_key() {
            return Err(ControlError::CorruptMetadata);
        }
        if window[0].index_id == window[1].index_id && window[0].shard == window[1].shard {
            return Err(ControlError::CorruptMetadata);
        }
    }
    let record = LiveRecord {
        node_id,
        incarnation,
        lease_id,
        report_seq,
        advert,
        reports,
    };
    if encode_live(cluster, native, &record) != bytes {
        return Err(ControlError::CorruptMetadata);
    }
    Ok(record)
}

// ---------------------------------------------------------------------------
// State.
// ---------------------------------------------------------------------------

fn encode_profile(writer: &mut Writer, record: &ProfileRecord) {
    let profile = record.profile;
    writer.u64(profile.node_id().get());
    writer.u32(profile.domain().get());
    writer.u8(profile.roles().get());
    writer.u8(record.mode.tag());
    writer.u8(profile.capacity().reader_slots());
    writer.u8(profile.capacity().writer_slots());
    writer.u8(profile.capacity().bootstrap_slots());
    writer.u16(profile.capacity().memory_units());
    writer.u16(profile.capacity().disk_units());
}

fn encode_managed(writer: &mut Writer, record: &ManagedRecord) {
    writer.u64(record.index_id.get());
    writer.u64(record.schema_version.get());
    writer.raw(&record.schema_sha);
    writer.u32(record.shard_count);
    writer.u16(record.routing_hash);
    writer.u64(record.routing_version);
    writer.u8(record.policy.readers());
    writer.u16(record.policy.reader_mem());
    writer.u16(record.policy.reader_disk());
    writer.u16(record.policy.writer_mem());
    writer.u16(record.policy.writer_disk());
    for shard in &record.shards {
        writer.u32(shard.shard_number);
        match shard.writer {
            Some(writer_intent) => {
                writer.u8(1);
                writer.u64(writer_intent.node_id.get());
                writer.u64(writer_intent.incarnation.get());
                writer.u64(writer_intent.assignment_rev.get());
            }
            None => writer.u8(0),
        }
        writer.u8(u8::try_from(shard.readers.len()).unwrap_or(u8::MAX));
        for reader in &shard.readers {
            writer.u64(reader.node_id.get());
            writer.u64(reader.incarnation.get());
            writer.u64(reader.assignment_rev.get());
            writer.u8(reader.mode.tag());
        }
    }
}

pub(crate) fn encode_state(cluster: &[u8; 16], native: u64, record: &StateRecord) -> Vec<u8> {
    let mut writer = Writer::new();
    writer.common(cluster, native);
    writer.u64(record.state_rev);
    writer.u64(record.last_writing_term);
    writer.u8(u8::try_from(record.profiles.len()).unwrap_or(u8::MAX));
    for profile in &record.profiles {
        encode_profile(&mut writer, profile);
    }
    writer.u8(u8::try_from(record.managed.len()).unwrap_or(u8::MAX));
    for managed in &record.managed {
        encode_managed(&mut writer, managed);
    }
    writer.finish(KIND_STATE)
}

fn decode_profile(reader: &mut Reader<'_>) -> ControlResult<ProfileRecord> {
    let node_id = NodeId::new(reader.u64()?).map_err(|_| ControlError::CorruptMetadata)?;
    let domain = FailureDomain::decode(reader.u32()?)?;
    let roles = RoleMask::decode(reader.u8()?)?;
    let mode = NodeMode::decode(reader.u8()?)?;
    let reader_slots = reader.u8()?;
    let writer_slots = reader.u8()?;
    let bootstrap_slots = reader.u8()?;
    let memory = reader.u16()?;
    let disk = reader.u16()?;
    let capacity = NodeCapacity::new(reader_slots, writer_slots, bootstrap_slots, memory, disk)
        .map_err(|_| ControlError::CorruptMetadata)?;
    let profile = NodeProfile::new(node_id, domain, roles, capacity)
        .map_err(|_| ControlError::CorruptMetadata)?;
    Ok(ProfileRecord { profile, mode })
}

fn decode_writer(reader: &mut Reader<'_>) -> ControlResult<WriterRecord> {
    Ok(WriterRecord {
        node_id: NodeId::new(reader.u64()?).map_err(|_| ControlError::CorruptMetadata)?,
        incarnation: Incarnation::decode(reader.u64()?)?,
        assignment_rev: AssignmentRevision::decode(reader.u64()?)?,
    })
}

fn decode_reader(reader: &mut Reader<'_>) -> ControlResult<ReaderRecord> {
    Ok(ReaderRecord {
        node_id: NodeId::new(reader.u64()?).map_err(|_| ControlError::CorruptMetadata)?,
        incarnation: Incarnation::decode(reader.u64()?)?,
        assignment_rev: AssignmentRevision::decode(reader.u64()?)?,
        mode: ReaderMode::decode(reader.u8()?)?,
    })
}

fn decode_managed(reader: &mut Reader<'_>) -> ControlResult<ManagedRecord> {
    let index_id = IndexId::new(reader.u64()?).map_err(|_| ControlError::CorruptMetadata)?;
    let schema_version =
        SchemaVersion::new(reader.u64()?).map_err(|_| ControlError::CorruptMetadata)?;
    let schema_sha = reader.array::<32>()?;
    if schema_sha.iter().all(|byte| *byte == 0) {
        return Err(ControlError::CorruptMetadata);
    }
    let shard_count = reader.u32()?;
    let routing_hash = reader.u16()?;
    let routing_version = reader.u64()?;
    // Validate a known canonical routing binding.
    RoutingTopology::decode(shard_count, routing_hash, routing_version)
        .map_err(|_| ControlError::CorruptMetadata)?;
    if shard_count == 0 || shard_count > MAX_TOTAL_SHARDS {
        return Err(ControlError::CorruptMetadata);
    }
    let readers = reader.u8()?;
    let reader_mem = reader.u16()?;
    let reader_disk = reader.u16()?;
    let writer_mem = reader.u16()?;
    let writer_disk = reader.u16()?;
    let policy = PlacementPolicy::new(readers, reader_mem, reader_disk, writer_mem, writer_disk)
        .map_err(|_| ControlError::CorruptMetadata)?;
    let mut shards = Vec::with_capacity(usize::try_from(shard_count).unwrap_or(0));
    for expected in 0..shard_count {
        let shard_number = reader.u32()?;
        if shard_number != expected {
            return Err(ControlError::CorruptMetadata);
        }
        let writer_present = reader.u8()?;
        let writer = match writer_present {
            0 => None,
            1 => Some(decode_writer(reader)?),
            _ => return Err(ControlError::CorruptMetadata),
        };
        let reader_count = reader.u8()?;
        if reader_count > 3 {
            return Err(ControlError::CorruptMetadata);
        }
        let mut reader_list = Vec::with_capacity(usize::from(reader_count));
        for _ in 0..reader_count {
            reader_list.push(decode_reader(reader)?);
        }
        shards.push(ShardRecord {
            shard_number,
            writer,
            readers: reader_list,
        });
    }
    Ok(ManagedRecord {
        index_id,
        schema_version,
        schema_sha,
        shard_count,
        routing_hash,
        routing_version,
        policy,
        shards,
    })
}

/// Sorted unique `(node, incarnation)` pairs that one desired state assigns.
///
/// A node appears at most once with one incarnation; a disagreement between two
/// assignments is corruption rather than two candidate bindings. The result is
/// bounded by [`MAX_NODES`] so every participant derivation shares one limit.
pub(crate) fn participant_incarnations(
    state: &StateRecord,
) -> ControlResult<Vec<(NodeId, Incarnation)>> {
    let mut participants: Vec<(NodeId, Incarnation)> = Vec::new();
    let mut record = |node: NodeId, incarnation: Incarnation| -> ControlResult<()> {
        match participants.binary_search_by_key(&node, |(id, _)| *id) {
            Ok(index) => {
                if participants[index].1 != incarnation {
                    return Err(ControlError::CorruptMetadata);
                }
            }
            Err(index) => participants.insert(index, (node, incarnation)),
        }
        Ok(())
    };
    for managed in &state.managed {
        for shard in &managed.shards {
            if let Some(writer) = &shard.writer {
                record(writer.node_id, writer.incarnation)?;
            }
            for reader in &shard.readers {
                record(reader.node_id, reader.incarnation)?;
            }
        }
    }
    if participants.len() > MAX_NODES {
        return Err(ControlError::LimitExceeded);
    }
    Ok(participants)
}

pub(crate) fn decode_state(
    bytes: &[u8],
    cluster: &[u8; 16],
    native: u64,
) -> ControlResult<StateRecord> {
    let body = parse_envelope(bytes, KIND_STATE)?;
    let mut reader = Reader::new(body);
    decode_common(&mut reader, cluster, native, true)?;
    let state_rev = reader.u64()?;
    let last_writing_term = reader.u64()?;
    if state_rev > VERSION_CAP || last_writing_term > VERSION_CAP {
        return Err(ControlError::CorruptMetadata);
    }
    if (state_rev == 0) != (last_writing_term == 0) {
        return Err(ControlError::CorruptMetadata);
    }
    let profile_count = reader.u8()?;
    if usize::from(profile_count) > MAX_NODES {
        return Err(ControlError::CorruptMetadata);
    }
    let mut profiles = Vec::with_capacity(usize::from(profile_count));
    for _ in 0..profile_count {
        profiles.push(decode_profile(&mut reader)?);
    }
    let managed_count = reader.u8()?;
    if usize::from(managed_count) > MAX_INDEXES {
        return Err(ControlError::CorruptMetadata);
    }
    let mut managed = Vec::with_capacity(usize::from(managed_count));
    for _ in 0..managed_count {
        managed.push(decode_managed(&mut reader)?);
    }
    if reader.remaining() != 0 {
        return Err(ControlError::CorruptMetadata);
    }
    let record = StateRecord {
        state_rev,
        last_writing_term,
        profiles,
        managed,
    };
    validate_state_structure(&record)?;
    if encode_state(cluster, native, &record) != bytes {
        return Err(ControlError::CorruptMetadata);
    }
    Ok(record)
}

/// Full structural validation: canonical ordering, cross references, resource
/// sums, anti-affinity and bounded admission. Used on decode and before commit.
pub(crate) fn validate_state_structure(record: &StateRecord) -> ControlResult<()> {
    if record.state_rev > VERSION_CAP || record.last_writing_term > VERSION_CAP {
        return Err(ControlError::CorruptMetadata);
    }
    if (record.state_rev == 0) != (record.last_writing_term == 0) {
        return Err(ControlError::CorruptMetadata);
    }
    if record.state_rev == 0 && (!record.profiles.is_empty() || !record.managed.is_empty()) {
        return Err(ControlError::CorruptMetadata);
    }
    if record.profiles.len() > MAX_NODES || record.managed.len() > MAX_INDEXES {
        return Err(ControlError::CorruptMetadata);
    }
    // Profiles: strictly ascending unique node ids.
    for window in record.profiles.windows(2) {
        if window[0].profile.node_id() >= window[1].profile.node_id() {
            return Err(ControlError::CorruptMetadata);
        }
    }
    // Managed indexes: strictly ascending unique ids, exact shard sequences.
    for window in record.managed.windows(2) {
        if window[0].index_id >= window[1].index_id {
            return Err(ControlError::CorruptMetadata);
        }
    }
    let mut total_shards = 0u32;
    for managed in &record.managed {
        if managed.shard_count == 0 || managed.shard_count > MAX_TOTAL_SHARDS {
            return Err(ControlError::CorruptMetadata);
        }
        if managed.routing_hash != 1 || managed.routing_version != 1 {
            return Err(ControlError::CorruptMetadata);
        }
        if managed.schema_sha.iter().all(|byte| *byte == 0) {
            return Err(ControlError::CorruptMetadata);
        }
        total_shards = total_shards
            .checked_add(managed.shard_count)
            .ok_or(ControlError::CorruptMetadata)?;
        if total_shards > MAX_TOTAL_SHARDS {
            return Err(ControlError::CorruptMetadata);
        }
        if managed.shards.len() != usize::try_from(managed.shard_count).unwrap_or(usize::MAX) {
            return Err(ControlError::CorruptMetadata);
        }
        for (expected, shard) in managed.shards.iter().enumerate() {
            if usize::try_from(shard.shard_number).ok() != Some(expected) {
                return Err(ControlError::CorruptMetadata);
            }
            validate_shard(record, managed, shard)?;
        }
    }
    validate_all_reservations(record)
}

fn validate_shard(
    record: &StateRecord,
    managed: &ManagedRecord,
    shard: &ShardRecord,
) -> ControlResult<()> {
    let target = usize::from(managed.policy.readers());
    if shard.readers.len() > target + 1 {
        return Err(ControlError::CorruptMetadata);
    }
    // Reader rows: strictly ascending unique node ids.
    for window in shard.readers.windows(2) {
        if window[0].node_id >= window[1].node_id {
            return Err(ControlError::CorruptMetadata);
        }
    }
    let mut drains = 0usize;
    let mut assigns = 0usize;
    let mut domains: Vec<u32> = Vec::with_capacity(shard.readers.len());
    for reader in &shard.readers {
        if reader.assignment_rev.get() > record.state_rev {
            return Err(ControlError::CorruptMetadata);
        }
        let profile = record
            .profile(reader.node_id)
            .ok_or(ControlError::CorruptMetadata)?;
        if !profile.profile.roles().has_reader() {
            return Err(ControlError::CorruptMetadata);
        }
        match reader.mode {
            ReaderMode::Assign => assigns += 1,
            ReaderMode::Drain => drains += 1,
        }
        let domain = profile.profile.domain().get();
        if domains.contains(&domain) {
            return Err(ControlError::CorruptMetadata);
        }
        domains.push(domain);
    }
    if drains > 1 || (drains == 1 && assigns > target) {
        return Err(ControlError::CorruptMetadata);
    }
    if let Some(writer) = &shard.writer {
        if writer.assignment_rev.get() > record.state_rev {
            return Err(ControlError::CorruptMetadata);
        }
        let profile = record
            .profile(writer.node_id)
            .ok_or(ControlError::CorruptMetadata)?;
        if !profile.profile.roles().has_writer() {
            return Err(ControlError::CorruptMetadata);
        }
    }
    Ok(())
}

fn validate_all_reservations(record: &StateRecord) -> ControlResult<()> {
    use std::collections::BTreeMap;
    let mut per_node: BTreeMap<NodeId, (u32, u32, u64, u64)> = BTreeMap::new();
    for managed in &record.managed {
        let policy = managed.policy;
        for shard in &managed.shards {
            if let Some(writer) = &shard.writer {
                let entry = per_node.entry(writer.node_id).or_default();
                entry.0 += 1;
                entry.2 += u64::from(policy.writer_mem());
                entry.3 += u64::from(policy.writer_disk());
            }
            for reader in &shard.readers {
                let entry = per_node.entry(reader.node_id).or_default();
                entry.1 += 1;
                entry.2 += u64::from(policy.reader_mem());
                entry.3 += u64::from(policy.reader_disk());
            }
        }
    }
    for (node, (writers, readers, memory, disk)) in per_node {
        let profile = record
            .profile(node)
            .ok_or(ControlError::CorruptMetadata)?
            .profile;
        if writers > u32::from(profile.capacity().writer_slots())
            || readers > u32::from(profile.capacity().reader_slots())
            || memory > u64::from(profile.capacity().memory_units())
            || disk > u64::from(profile.capacity().disk_units())
        {
            return Err(ControlError::CorruptMetadata);
        }
    }
    Ok(())
}
