//! Deterministic sticky placement scheduler (plan §6).
//!
//! Pure, deterministic, bounded: no I/O, randomness, clocks or hash-order
//! dependence. Exactly one transition per successful step. Hard resource,
//! role, format, failure-domain and bootstrap-budget constraints are applied
//! before deterministic scoring; there is no elective balance or locality move.

use std::collections::BTreeMap;

use crate::catalog::{IndexId, SchemaVersion};

use super::codec::validate_state_structure;
use super::store::Snapshot;
use super::types::MAX_PENDING_BOOTSTRAP;
use super::types::{
    AssignmentRevision, ControlError, ControlResult, Incarnation, ManagedRecord, NodeId, NodeMode,
    ObservedReader, ReaderMode, ReaderRecord, ShardRecord, StateRecord, WriterRecord,
};

/// The role a candidate is being selected for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Role {
    Reader,
    Writer,
}

/// One desired-state transition.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Step {
    RemoveManaged(IndexId),
    ResetSchema {
        index: IndexId,
        schema_version: SchemaVersion,
        schema_sha: [u8; 32],
    },
    RemoveWriter {
        index: IndexId,
        shard: u32,
    },
    RemoveReader {
        index: IndexId,
        shard: u32,
        node: NodeId,
        rev: AssignmentRevision,
    },
    AssignWriter {
        index: IndexId,
        shard: u32,
        node: NodeId,
        incarnation: Incarnation,
    },
    ReplaceWriter {
        index: IndexId,
        shard: u32,
        node: NodeId,
        incarnation: Incarnation,
    },
    AddReader {
        index: IndexId,
        shard: u32,
        node: NodeId,
        incarnation: Incarnation,
    },
    MarkDrain {
        index: IndexId,
        shard: u32,
        node: NodeId,
        rev: AssignmentRevision,
    },
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Usage {
    reader_slots: u32,
    writer_slots: u32,
    memory: u64,
    disk: u64,
}

fn usage_map(snapshot: &Snapshot) -> BTreeMap<NodeId, Usage> {
    let mut usage: BTreeMap<NodeId, Usage> = BTreeMap::new();
    for managed in &snapshot.state.managed {
        let policy = managed.policy;
        for shard in &managed.shards {
            if let Some(writer) = &shard.writer {
                let entry = usage.entry(writer.node_id).or_default();
                entry.writer_slots += 1;
                entry.memory += u64::from(policy.writer_mem());
                entry.disk += u64::from(policy.writer_disk());
            }
            for reader in &shard.readers {
                let entry = usage.entry(reader.node_id).or_default();
                entry.reader_slots += 1;
                entry.memory += u64::from(policy.reader_mem());
                entry.disk += u64::from(policy.reader_disk());
            }
        }
    }
    usage
}

fn pending_map(snapshot: &Snapshot) -> (u32, BTreeMap<NodeId, u32>) {
    let mut cluster = 0u32;
    let mut per_node: BTreeMap<NodeId, u32> = BTreeMap::new();
    for managed in &snapshot.state.managed {
        for shard in &managed.shards {
            for reader in &shard.readers {
                if reader.mode != ReaderMode::Assign {
                    continue;
                }
                let observed = snapshot.observed_reader(managed, shard, reader);
                // A complete Empty or ready report is received; only absent,
                // bootstrapping and released states still count as pending.
                if !observed.received() {
                    cluster += 1;
                    *per_node.entry(reader.node_id).or_default() += 1;
                }
            }
        }
    }
    (cluster, per_node)
}

/// Select the best eligible node/incarnation for a new placement (plan §6).
pub(crate) fn select_candidate(
    snapshot: &Snapshot,
    managed: &ManagedRecord,
    shard: &ShardRecord,
    role: Role,
    replacing_writer: bool,
) -> Option<(NodeId, Incarnation)> {
    let usage = usage_map(snapshot);
    let (cluster_pending, node_pending) = pending_map(snapshot);
    type CandidateScore = (u32, u64, u64, NodeId);
    type Candidate = (CandidateScore, NodeId, Incarnation);
    let mut best: Option<Candidate> = None;
    for profile in &snapshot.state.profiles {
        if profile.mode != NodeMode::Enabled {
            continue;
        }
        let node = profile.profile.node_id();
        let roles = profile.profile.roles();
        let role_ok = match role {
            Role::Reader => roles.has_reader(),
            Role::Writer => roles.has_writer(),
        };
        if !role_ok {
            continue;
        }
        let Some(obs) = snapshot.nodes.get(&node) else {
            continue;
        };
        let Some(epoch) = obs.epoch else { continue };
        let Some(live) = obs.live.as_ref() else {
            continue;
        };
        if live.incarnation != epoch.incarnation {
            continue;
        }
        if live.advert.format_major() != super::types::CORE_FORMAT_MAJOR
            || live.advert.format_minor() != super::types::CORE_FORMAT_MINOR
        {
            continue;
        }
        let advert_role_ok = match role {
            Role::Reader => live.advert.roles().has_reader(),
            Role::Writer => live.advert.roles().has_writer(),
        };
        if !advert_role_ok {
            continue;
        }
        let capacity = profile.profile.capacity();
        let current = usage.get(&node).copied().unwrap_or_default();
        match role {
            Role::Writer => {
                if current.writer_slots + 1 > u32::from(capacity.writer_slots()) {
                    continue;
                }
                if current.memory + u64::from(managed.policy.writer_mem())
                    > u64::from(capacity.memory_units())
                    || current.disk + u64::from(managed.policy.writer_disk())
                        > u64::from(capacity.disk_units())
                {
                    continue;
                }
                if replacing_writer && shard.writer.is_some_and(|old| old.node_id == node) {
                    continue;
                }
            }
            Role::Reader => {
                if current.reader_slots + 1 > u32::from(capacity.reader_slots()) {
                    continue;
                }
                if current.memory + u64::from(managed.policy.reader_mem())
                    > u64::from(capacity.memory_units())
                    || current.disk + u64::from(managed.policy.reader_disk())
                        > u64::from(capacity.disk_units())
                {
                    continue;
                }
                let domain = profile.profile.domain().get();
                let duplicate = shard.readers.iter().any(|reader| {
                    snapshot
                        .state
                        .profile(reader.node_id)
                        .is_some_and(|record| record.profile.domain().get() == domain)
                });
                if duplicate {
                    continue;
                }
                if cluster_pending + 1 > MAX_PENDING_BOOTSTRAP {
                    continue;
                }
                let node_pending = node_pending.get(&node).copied().unwrap_or(0);
                if node_pending + 1 > u32::from(capacity.bootstrap_slots()) {
                    continue;
                }
            }
        }
        let score = (
            current.reader_slots + current.writer_slots,
            current.memory,
            current.disk,
            node,
        );
        if best
            .as_ref()
            .is_none_or(|(best_score, _, _)| score < *best_score)
        {
            best = Some((score, node, live.incarnation));
        }
    }
    best.map(|(_, node, incarnation)| (node, incarnation))
}

pub(crate) fn membership_invalid(
    snapshot: &Snapshot,
    node: NodeId,
    incarnation: Incarnation,
    reader: bool,
) -> bool {
    let Some(obs) = snapshot.nodes.get(&node) else {
        return true;
    };
    let Some(epoch) = obs.epoch else { return true };
    if epoch.incarnation != incarnation {
        return true;
    }
    let Some(live) = obs.live.as_ref() else {
        return true;
    };
    if live.incarnation != incarnation {
        return true;
    }
    if live.advert.format_major() != super::types::CORE_FORMAT_MAJOR
        || live.advert.format_minor() != super::types::CORE_FORMAT_MINOR
    {
        return true;
    }
    if reader {
        !live.advert.roles().has_reader()
    } else {
        !live.advert.roles().has_writer()
    }
}

pub(crate) fn profile_enabled(snapshot: &Snapshot, node: NodeId) -> bool {
    snapshot
        .state
        .profile(node)
        .is_some_and(|record| record.mode == NodeMode::Enabled)
}

/// The observational activate-before-drain readiness predicate (plan §6 P3).
pub(crate) fn drain_readiness(
    snapshot: &Snapshot,
    managed: &ManagedRecord,
    shard: &ShardRecord,
    old: &ReaderRecord,
) -> bool {
    let target = usize::from(managed.policy.readers());
    let old_observed = snapshot.observed_reader(managed, shard, old);
    let mut counts: BTreeMap<(u64, [u8; 32]), usize> = BTreeMap::new();
    let mut others = 0usize;
    for reader in &shard.readers {
        if reader.mode != ReaderMode::Assign || reader.node_id == old.node_id {
            continue;
        }
        if !profile_enabled(snapshot, reader.node_id) {
            continue;
        }
        others += 1;
        if let ObservedReader::ReportedReady {
            generation,
            manifest_digest,
        } = snapshot.observed_reader(managed, shard, reader)
        {
            *counts.entry((generation, manifest_digest)).or_default() += 1;
        }
    }
    if others < target {
        return false;
    }
    match old_observed {
        ObservedReader::ReportedReady {
            generation,
            manifest_digest,
        } => {
            counts
                .get(&(generation, manifest_digest))
                .copied()
                .unwrap_or(0)
                >= target
        }
        _ => counts.values().any(|count| *count >= target),
    }
}

/// Choose exactly one actionable step, or `None` for a stable state.
pub(crate) fn choose_step(snapshot: &Snapshot) -> ControlResult<Option<Step>> {
    // P-2: catalog invalidation / binding reset.
    for managed in &snapshot.state.managed {
        let metadata = snapshot
            .catalog_entry(managed.index_id)
            .ok_or(ControlError::CorruptMetadata)?;
        if !metadata.lifecycle().admits_placement() {
            return Ok(Some(Step::RemoveManaged(managed.index_id)));
        }
        if metadata.schema_version().get() != managed.schema_version.get()
            || metadata.schema_sha() != &managed.schema_sha
        {
            return Ok(Some(Step::ResetSchema {
                index: managed.index_id,
                schema_version: metadata.schema_version(),
                schema_sha: *metadata.schema_sha(),
            }));
        }
    }

    // P-1: invalid membership / retiring release.
    for managed in &snapshot.state.managed {
        for shard in &managed.shards {
            if let Some(writer) = &shard.writer
                && membership_invalid(snapshot, writer.node_id, writer.incarnation, false)
            {
                return Ok(Some(Step::RemoveWriter {
                    index: managed.index_id,
                    shard: shard.shard_number,
                }));
            }
            let mut sorted: Vec<&ReaderRecord> = shard.readers.iter().collect();
            sorted.sort_by_key(|reader| reader.node_id);
            for reader in sorted {
                if reader.mode == ReaderMode::Drain
                    && matches!(
                        snapshot.observed_reader(managed, shard, reader),
                        ObservedReader::Released
                    )
                {
                    return Ok(Some(Step::RemoveReader {
                        index: managed.index_id,
                        shard: shard.shard_number,
                        node: reader.node_id,
                        rev: reader.assignment_rev,
                    }));
                }
                if membership_invalid(snapshot, reader.node_id, reader.incarnation, true) {
                    return Ok(Some(Step::RemoveReader {
                        index: managed.index_id,
                        shard: shard.shard_number,
                        node: reader.node_id,
                        rev: reader.assignment_rev,
                    }));
                }
            }
        }
    }

    // P-1 cleanup: cancel an already-satisfied replacement (target+1 Assign).
    for managed in &snapshot.state.managed {
        let target = usize::from(managed.policy.readers());
        for shard in &managed.shards {
            if shard
                .readers
                .iter()
                .any(|reader| reader.mode == ReaderMode::Drain)
            {
                continue;
            }
            let assigns: Vec<&ReaderRecord> = shard
                .readers
                .iter()
                .filter(|reader| reader.mode == ReaderMode::Assign)
                .collect();
            if assigns.len() != target + 1 {
                continue;
            }
            if !assigns
                .iter()
                .all(|reader| profile_enabled(snapshot, reader.node_id))
            {
                continue;
            }
            let highest = assigns.iter().max_by_key(|reader| reader.node_id).copied();
            if let Some(highest) = highest
                && drain_readiness(snapshot, managed, shard, highest)
            {
                return Ok(Some(Step::MarkDrain {
                    index: managed.index_id,
                    shard: shard.shard_number,
                    node: highest.node_id,
                    rev: highest.assignment_rev,
                }));
            }
        }
    }

    // P0: missing safe writer intent.
    for managed in &snapshot.state.managed {
        for shard in &managed.shards {
            match &shard.writer {
                None => {
                    if let Some((node, incarnation)) =
                        select_candidate(snapshot, managed, shard, Role::Writer, false)
                    {
                        return Ok(Some(Step::AssignWriter {
                            index: managed.index_id,
                            shard: shard.shard_number,
                            node,
                            incarnation,
                        }));
                    }
                }
                Some(writer) => {
                    let draining = snapshot
                        .state
                        .profile(writer.node_id)
                        .is_some_and(|record| record.mode == NodeMode::Draining);
                    if draining {
                        match select_candidate(snapshot, managed, shard, Role::Writer, true) {
                            Some((node, incarnation)) => {
                                return Ok(Some(Step::ReplaceWriter {
                                    index: managed.index_id,
                                    shard: shard.shard_number,
                                    node,
                                    incarnation,
                                }));
                            }
                            None => {
                                return Ok(Some(Step::RemoveWriter {
                                    index: managed.index_id,
                                    shard: shard.shard_number,
                                }));
                            }
                        }
                    }
                }
            }
        }
    }

    // P1: restore the first reader placement.
    for managed in &snapshot.state.managed {
        let target = usize::from(managed.policy.readers());
        for shard in &managed.shards {
            let assign = shard
                .readers
                .iter()
                .filter(|reader| reader.mode == ReaderMode::Assign)
                .count();
            let total = shard.readers.len();
            if assign == 0
                && total < target + 1
                && let Some((node, incarnation)) =
                    select_candidate(snapshot, managed, shard, Role::Reader, false)
            {
                return Ok(Some(Step::AddReader {
                    index: managed.index_id,
                    shard: shard.shard_number,
                    node,
                    incarnation,
                }));
            }
        }
    }

    // P2: restore the target reader count.
    for managed in &snapshot.state.managed {
        let target = usize::from(managed.policy.readers());
        for shard in &managed.shards {
            let assign = shard
                .readers
                .iter()
                .filter(|reader| reader.mode == ReaderMode::Assign)
                .count();
            let total = shard.readers.len();
            if assign >= 1
                && assign < target
                && total <= target
                && let Some((node, incarnation)) =
                    select_candidate(snapshot, managed, shard, Role::Reader, false)
            {
                return Ok(Some(Step::AddReader {
                    index: managed.index_id,
                    shard: shard.shard_number,
                    node,
                    incarnation,
                }));
            }
        }
    }

    // P3: graceful reader replacement.
    for managed in &snapshot.state.managed {
        let target = usize::from(managed.policy.readers());
        for shard in &managed.shards {
            if shard
                .readers
                .iter()
                .any(|reader| reader.mode == ReaderMode::Drain)
            {
                continue;
            }
            let mut candidates: Vec<&ReaderRecord> = shard
                .readers
                .iter()
                .filter(|reader| {
                    reader.mode == ReaderMode::Assign
                        && snapshot
                            .state
                            .profile(reader.node_id)
                            .is_some_and(|record| record.mode == NodeMode::Draining)
                })
                .collect();
            candidates.sort_by_key(|reader| reader.node_id);
            let Some(old) = candidates.first().copied() else {
                continue;
            };
            if drain_readiness(snapshot, managed, shard, old) {
                return Ok(Some(Step::MarkDrain {
                    index: managed.index_id,
                    shard: shard.shard_number,
                    node: old.node_id,
                    rev: old.assignment_rev,
                }));
            }
            if shard.readers.len() < target + 1
                && let Some((node, incarnation)) =
                    select_candidate(snapshot, managed, shard, Role::Reader, false)
            {
                return Ok(Some(Step::AddReader {
                    index: managed.index_id,
                    shard: shard.shard_number,
                    node,
                    incarnation,
                }));
            }
        }
    }

    Ok(None)
}

/// Apply one chosen step to a copied state and return the incremented record.
pub(crate) fn apply_step(snapshot: &Snapshot, step: Step) -> ControlResult<StateRecord> {
    let mut state = snapshot.state.clone();
    let revision = state.next_state_revision()?;
    let next = revision.get();

    match step {
        Step::RemoveManaged(index) => {
            state.managed.retain(|record| record.index_id != index);
        }
        Step::ResetSchema {
            index,
            schema_version,
            schema_sha,
        } => {
            let record = state
                .managed
                .iter_mut()
                .find(|record| record.index_id == index)
                .ok_or(ControlError::CorruptMetadata)?;
            record.schema_version = schema_version;
            record.schema_sha = schema_sha;
            for shard in &mut record.shards {
                shard.writer = None;
                shard.readers.clear();
            }
        }
        Step::RemoveWriter { index, shard } => {
            let shard = shard_mut(&mut state, index, shard)?;
            shard.writer = None;
        }
        Step::RemoveReader {
            index,
            shard,
            node,
            rev,
        } => {
            let shard = shard_mut(&mut state, index, shard)?;
            shard
                .readers
                .retain(|reader| !(reader.node_id == node && reader.assignment_rev == rev));
        }
        Step::AssignWriter {
            index,
            shard,
            node,
            incarnation,
        }
        | Step::ReplaceWriter {
            index,
            shard,
            node,
            incarnation,
        } => {
            let shard = shard_mut(&mut state, index, shard)?;
            shard.writer = Some(WriterRecord {
                node_id: node,
                incarnation,
                assignment_rev: revision,
            });
        }
        Step::AddReader {
            index,
            shard,
            node,
            incarnation,
        } => {
            let shard = shard_mut(&mut state, index, shard)?;
            shard.readers.push(ReaderRecord {
                node_id: node,
                incarnation,
                assignment_rev: revision,
                mode: ReaderMode::Assign,
            });
            shard.readers.sort_by_key(|reader| reader.node_id);
        }
        Step::MarkDrain {
            index,
            shard,
            node,
            rev,
        } => {
            let shard = shard_mut(&mut state, index, shard)?;
            let reader = shard
                .readers
                .iter_mut()
                .find(|reader| reader.node_id == node && reader.assignment_rev == rev)
                .ok_or(ControlError::CorruptMetadata)?;
            reader.mode = ReaderMode::Drain;
        }
    }

    state.state_rev = next;
    state.last_writing_term = snapshot.term.term;
    validate_state_structure(&state)?;
    Ok(state)
}

fn shard_mut(
    state: &mut StateRecord,
    index: IndexId,
    shard_number: u32,
) -> ControlResult<&mut ShardRecord> {
    let managed = state
        .managed
        .iter_mut()
        .find(|record| record.index_id == index)
        .ok_or(ControlError::CorruptMetadata)?;
    managed
        .shards
        .get_mut(usize::try_from(shard_number).unwrap_or(usize::MAX))
        .ok_or(ControlError::CorruptMetadata)
}

/// A static, low-cardinality tag for telemetry (never per-shard data).
pub(crate) fn step_kind(step: &Step) -> &'static str {
    match step {
        Step::RemoveManaged(_) => "remove_managed",
        Step::ResetSchema { .. } => "reset_schema",
        Step::RemoveWriter { .. } => "remove_writer",
        Step::RemoveReader { .. } => "remove_reader",
        Step::AssignWriter { .. } => "assign_writer",
        Step::ReplaceWriter { .. } => "replace_writer",
        Step::AddReader { .. } => "add_reader",
        Step::MarkDrain { .. } => "mark_drain",
    }
}
