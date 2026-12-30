//! D05-I cross-process Search Node lifecycle integration qualification.
//!
//! These cases compose the merged D05 contracts through real production host
//! entry points, an owned authenticated etcd cluster, scoped RustFS identities
//! and independent raw/QPUB/Core observations. The test-only child commands
//! below exist only in the crate `cfg(test)` build; they are never part of a
//! production binary, RPC or host configuration surface.

#![allow(clippy::too_many_arguments)]
#![allow(clippy::too_many_lines)]

use std::collections::HashMap;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use quervant_core::contract::mutation::{
    MutationAction, MutationBatch, MutationCommand, MutationTarget,
};
use tokio_util::sync::CancellationToken;

use crate::local::{
    AdmitOutcome, LocalError, LocalReaderTarget, LocalWriterTarget, OperationOutcome, Phase,
    ReaderError, ReaderObservation, ReaderPin, TransitionProbes, WriterError, WriterObservation,
    WriterOperationError, WriterOperationOutcome,
};

use super::*;
use crate::host::test_support;
use crate::local::ScopedObjectStore;

const INTEGRATION_SELF_MODE: &str = "integration-i";
const INTEGRATION_COORDINATOR_SELF_MODE: &str = "integration-i-coordinator";

const R01_FULL_CASE: &str =
    "host::tests_real::integration_i::integration_i_real_r01_enrollment_empty_committed_active";
const R02_FULL_CASE: &str = "host::tests_real::integration_i::integration_i_real_r02_pinned_reader_replacement_and_capacity";
const R03_FULL_CASE: &str =
    "host::tests_real::integration_i::integration_i_real_r03_fenced_writer_handoff_and_ambiguity";
const R04_FULL_CASE: &str =
    "host::tests_real::integration_i::integration_i_real_r04_failover_node_loss_restart";
const R05_FULL_CASE: &str =
    "host::tests_real::integration_i::integration_i_real_r05_stale_reports_assignment_and_recovery";
const R06_FULL_CASE: &str =
    "host::tests_real::integration_i::integration_i_real_r06_outages_cancellation_cleanup";

fn integration_child_requested() -> bool {
    std::env::var("QUERVANT_HOST_SELF_CHILD").ok().as_deref() == Some(INTEGRATION_SELF_MODE)
}

fn integration_coordinator_child_requested() -> bool {
    std::env::var("QUERVANT_HOST_SELF_CHILD").ok().as_deref()
        == Some(INTEGRATION_COORDINATOR_SELF_MODE)
}

fn integration_phase_token(phase: Phase) -> &'static str {
    match phase {
        Phase::Queued => "QUEUED",
        Phase::Opening => "OPENING",
        Phase::Active => "ACTIVE",
        Phase::Retiring => "RETIRING",
    }
}

fn integration_operation_outcome_token(outcome: Option<OperationOutcome>) -> &'static str {
    match outcome {
        None => "NONE",
        Some(OperationOutcome::Installed) => "INSTALLED",
        Some(OperationOutcome::Cancelled) => "CANCELLED",
        Some(OperationOutcome::Deadline) => "DEADLINE",
        Some(OperationOutcome::ProofRejected) => "PROOF_REJECTED",
        Some(OperationOutcome::OpenFailed) => "OPEN_FAILED",
        Some(OperationOutcome::CleanupPending) => "CLEANUP_PENDING",
    }
}

fn integration_reader_error_token(error: ReaderError) -> &'static str {
    match error {
        ReaderError::NotReader => "NOT_READER",
        ReaderError::Proof(_) => "READER_PROOF",
        ReaderError::AuthorityUnavailable => "READER_AUTHORITY_UNAVAILABLE",
        ReaderError::PointerMissing => "READER_POINTER_MISSING",
        ReaderError::PointerMalformed => "READER_POINTER_MALFORMED",
        ReaderError::PointerOversized => "READER_POINTER_OVERSIZED",
        ReaderError::Recovering => "READER_RECOVERING",
        ReaderError::EnrollmentUnavailable => "READER_ENROLLMENT_UNAVAILABLE",
        ReaderError::BindingMismatch => "READER_BINDING_MISMATCH",
        ReaderError::DivergentEqualGeneration => "READER_DIVERGENT_GENERATION",
        ReaderError::TargetRegression => "READER_TARGET_REGRESSION",
        ReaderError::NotReady => "READER_NOT_READY",
        ReaderError::OpenFailed => "OPEN_FAILED",
        ReaderError::Unavailable => "READER_UNAVAILABLE",
        ReaderError::Cancelled => "READER_CANCELLED",
        ReaderError::Deadline => "READER_DEADLINE",
        ReaderError::Capacity => "READER_CAPACITY",
        ReaderError::CleanupPending => "READER_CLEANUP_PENDING",
        ReaderError::InvalidConfiguration => "READER_INVALID_CONFIGURATION",
        ReaderError::StaleCompletion => "READER_STALE_COMPLETION",
        ReaderError::WorkspaceResidue => "READER_WORKSPACE_RESIDUE",
        ReaderError::Report(_) => "READER_REPORT",
    }
}

fn integration_insert_batch(key: &str, body: &str) -> MutationBatch {
    MutationBatch::new(vec![MutationCommand::new(
        MutationTarget::Key(DocumentKey::new(key).unwrap()),
        MutationAction::Insert(document(key, body)),
    )])
}

fn integration_assignment(
    role: AssignmentRole,
    shard_number: u32,
    node_value: u64,
    incarnation_value: u64,
    revision_value: u64,
) -> Option<Assignment> {
    let shard = RoutingTopology::new(2)
        .ok()?
        .shard(cid(), index_id(), shard_number)
        .ok()?;
    Assignment::new(
        shard,
        role,
        NodeId::new(node_value).ok()?,
        Incarnation::new(incarnation_value).ok()?,
        AssignmentRevision::new(revision_value).ok()?,
    )
    .ok()
}

fn integration_assignment_args(parts: &[&str], offset: usize) -> Option<(u32, u64, u64, u64)> {
    Some((
        parts.get(offset)?.parse::<u32>().ok()?,
        parts.get(offset + 1)?.parse::<u64>().ok()?,
        parts.get(offset + 2)?.parse::<u64>().ok()?,
        parts.get(offset + 3)?.parse::<u64>().ok()?,
    ))
}

fn integration_error_token(debug: String) -> String {
    let token: String = debug
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
        .take(64)
        .collect();
    if token.is_empty() {
        "REFUSED".to_owned()
    } else {
        token
    }
}

fn integration_writer_error_token(error: WriterOperationError) -> &'static str {
    match error {
        WriterOperationError::Writer(error) => match error {
            WriterError::NotWriter => "WRITER_NOT_WRITER",
            WriterError::Proof(_) => "WRITER_PROOF",
            WriterError::AuthorityUnavailable => "WRITER_AUTHORITY_UNAVAILABLE",
            WriterError::PointerMissing => "WRITER_POINTER_MISSING",
            WriterError::PointerMalformed => "WRITER_POINTER_MALFORMED",
            WriterError::PointerOversized => "WRITER_POINTER_OVERSIZED",
            WriterError::Recovering => "WRITER_RECOVERING",
            WriterError::EnrollmentUnavailable => "WRITER_ENROLLMENT_UNAVAILABLE",
            WriterError::GrantUnavailable => "WRITER_GRANT_UNAVAILABLE",
            WriterError::GrantMismatch => "WRITER_GRANT_MISMATCH",
            WriterError::AssignmentMismatch => "WRITER_ASSIGNMENT_MISMATCH",
            WriterError::BindingMismatch => "WRITER_BINDING_MISMATCH",
            WriterError::OwnerMismatch => "WRITER_OWNER_MISMATCH",
            WriterError::DivergentEqualGeneration => "WRITER_DIVERGENT_GENERATION",
            WriterError::TargetRegression => "WRITER_TARGET_REGRESSION",
            WriterError::RegressiveAuthority => "WRITER_REGRESSIVE_AUTHORITY",
            WriterError::NotReady => "WRITER_NOT_READY",
            WriterError::OpenFailed => "WRITER_OPEN_FAILED",
            WriterError::Unavailable => "WRITER_UNAVAILABLE",
            WriterError::Cancelled => "WRITER_CANCELLED",
            WriterError::Deadline => "WRITER_DEADLINE",
            WriterError::Capacity => "WRITER_CAPACITY",
            WriterError::CleanupPending => "WRITER_CLEANUP_PENDING",
            WriterError::InvalidConfiguration => "WRITER_INVALID_CONFIGURATION",
            WriterError::StaleCompletion => "WRITER_STALE_COMPLETION",
            WriterError::WorkspaceResidue => "WRITER_WORKSPACE_RESIDUE",
            WriterError::PublicationPending => "WRITER_PUBLICATION_PENDING",
        },
        WriterOperationError::Core(crate::local::CoreStage::Apply) => "CORE_APPLY",
        WriterOperationError::Core(crate::local::CoreStage::Prepare) => "CORE_PREPARE",
        WriterOperationError::Core(crate::local::CoreStage::Confirm) => "CORE_CONFIRM",
        WriterOperationError::RandomUnavailable => "RANDOM_UNAVAILABLE",
        WriterOperationError::E2Transport => "E2_TRANSPORT",
        WriterOperationError::E2InvalidReply => "E2_INVALID_REPLY",
        WriterOperationError::D04Failed => "D04_FAILED",
        WriterOperationError::ConfirmationRefused => "CONFIRMATION_REFUSED",
        WriterOperationError::PendingPublication => "PENDING_PUBLICATION",
    }
}

fn integration_local_error_token(error: LocalError) -> &'static str {
    match error {
        LocalError::Unproven(_) => "UNPROVEN",
        LocalError::Capacity(_) => "CAPACITY",
        LocalError::CapacityConfig(_) => "CAPACITY_CONFIG",
        LocalError::QueueFull => "QUEUE_FULL",
        LocalError::AdmissionClosed => "ADMISSION_CLOSED",
        LocalError::CleanupPending(_) => "CLEANUP_PENDING",
        LocalError::GenerationExhausted => "GENERATION_EXHAUSTED",
        LocalError::UnknownOperation => "UNKNOWN_OPERATION",
        LocalError::InvalidConfiguration => "INVALID_CONFIGURATION",
        LocalError::Deadline(_) => "DEADLINE",
        LocalError::Cancelled(_) => "CANCELLED",
        LocalError::Stale(_) => "STALE",
    }
}

fn write_integration_frame(line: &str) {
    use std::io::Write;
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "{line}").expect("write integration frame");
    stdout.flush().expect("flush integration frame");
}

fn integration_observation_token(observation: ReaderObservation) -> &'static str {
    match observation {
        ReaderObservation::Unavailable => "UNAVAILABLE",
        ReaderObservation::Opening => "OPENING",
        ReaderObservation::Empty => "EMPTY",
        ReaderObservation::Ready => "READY",
        ReaderObservation::Draining => "DRAINING",
        ReaderObservation::Released => "RELEASED",
    }
}

fn integration_writer_observation_token(observation: WriterObservation) -> &'static str {
    match observation {
        WriterObservation::Unavailable => "UNAVAILABLE",
        WriterObservation::Opening => "OPENING",
        WriterObservation::Empty => "EMPTY",
        WriterObservation::Ready => "READY",
        WriterObservation::Draining => "DRAINING",
        WriterObservation::Released => "RELEASED",
    }
}

fn integration_target_token_reader(target: Option<LocalReaderTarget>) -> String {
    match target {
        None => "NONE".to_owned(),
        Some(LocalReaderTarget::Empty) => "EMPTY".to_owned(),
        Some(LocalReaderTarget::Committed(descriptor)) => {
            format!("COMMITTED:{}", descriptor.generation().get())
        }
    }
}

fn integration_target_token_writer(target: Option<LocalWriterTarget>) -> String {
    match target {
        None => "NONE".to_owned(),
        Some(LocalWriterTarget::Empty) => "EMPTY".to_owned(),
        Some(LocalWriterTarget::Committed(descriptor)) => {
            format!("COMMITTED:{}", descriptor.generation().get())
        }
    }
}

fn integration_stat_frame(id: &str) -> Option<String> {
    let (owner, reader, writer, _store) = test_support::take_integration_runtime_snapshot()?;
    let snapshot = owner.snapshot();
    let held = snapshot.held;
    let peak = snapshot.peak;
    let lifecycle = test_support::lifecycle_stats();
    let lifecycle_observed = lifecycle.map_or(0, |stats| stats.observed());
    let lifecycle_pre_dispatch = lifecycle.map_or(0, |stats| stats.pre_dispatch_rejections());
    Some(format!(
        "QVI\t{id}\tSTAT\tOK\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
        snapshot.records,
        snapshot.queued,
        snapshot.unsettled_tasks,
        snapshot.pins,
        snapshot.predispatch_calls,
        snapshot.active_calls,
        snapshot.tasks_started,
        snapshot.released,
        peak.reader_slots(),
        peak.writer_slots(),
        peak.materialization_slots(),
        peak.memory_mib(),
        peak.workspace_mib(),
        held.reader_slots(),
        held.writer_slots(),
        held.materialization_slots(),
        held.memory_mib(),
        held.workspace_mib(),
        reader.core_opens(),
        reader.qpub_reads(),
        reader.evidence_observations(),
        writer.core_opens(),
        writer.qpub_reads(),
        writer.evidence_observations(),
        writer.core_confirmation_calls(),
        u8::from(reader.verified_workspace_clean()),
        u8::from(writer.verified_workspace_clean()),
        u8::from(snapshot.admission_closed),
        u8::from(snapshot.cleanup_pending),
        reader.known_records(),
        writer.known_records(),
        lifecycle_observed,
        lifecycle_pre_dispatch,
    ))
}

async fn integration_command_loop(
    pins: Arc<StdMutex<HashMap<String, ReaderPin<ScopedObjectStore<S3ObjectStore>>>>>,
) {
    use tokio::io::AsyncBufReadExt;

    let stdin = tokio::io::BufReader::new(tokio::io::stdin());
    let mut lines = stdin.lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let parts: Vec<&str> = line.trim().split('\t').collect();
        let Some(id) = parts.first().copied().filter(|id| !id.is_empty()) else {
            continue;
        };
        let id = id.to_owned();
        match parts.get(1).copied() {
            Some("STAT") => {
                let frame = integration_stat_frame(&id)
                    .unwrap_or_else(|| format!("QVI\t{id}\tSTAT\tERR\tNO_RUNTIME"));
                write_integration_frame(&frame);
            }
            Some("STATUS") => {
                let role = parts.get(2).copied().unwrap_or("");
                let parsed = integration_assignment_args(&parts, 3);
                let frame = (|| -> Option<String> {
                    let (shard, node_value, incarnation, revision) = parsed?;
                    let assignment = integration_assignment(
                        if role == "writer" {
                            AssignmentRole::WriterIntent
                        } else {
                            AssignmentRole::Reader
                        },
                        shard,
                        node_value,
                        incarnation,
                        revision,
                    )?;
                    let (owner, reader, writer, _store) =
                        test_support::take_integration_runtime_snapshot()?;
                    let _ = owner;
                    if role == "writer" {
                        let status = writer.status(assignment);
                        Some(format!(
                            "QVI\t{id}\tSTATUS\tOK\t{}\t{}\t{}",
                            integration_writer_observation_token(status.observation),
                            status.operation.map_or(0, |op| op.generation()),
                            integration_target_token_writer(status.target),
                        ))
                    } else {
                        let status = reader.status(assignment);
                        Some(format!(
                            "QVI\t{id}\tSTATUS\tOK\t{}\t{}\t{}",
                            integration_observation_token(status.observation),
                            status.operation.map_or(0, |op| op.generation()),
                            integration_target_token_reader(status.target),
                        ))
                    }
                })()
                .unwrap_or_else(|| format!("QVI\t{id}\tSTATUS\tERR\tINVALID"));
                write_integration_frame(&frame);
            }
            Some("PIN") => {
                let token = parts.get(2).copied().unwrap_or("").to_owned();
                let parsed = integration_assignment_args(&parts, 3);
                let pins = Arc::clone(&pins);
                tokio::spawn(async move {
                    let Some((shard, node_value, incarnation, revision)) = parsed else {
                        write_integration_frame(&format!("QVI\t{id}\tPIN\tERR\tINVALID"));
                        return;
                    };
                    let Some(assignment) = integration_assignment(
                        AssignmentRole::Reader,
                        shard,
                        node_value,
                        incarnation,
                        revision,
                    ) else {
                        write_integration_frame(&format!("QVI\t{id}\tPIN\tERR\tINVALID"));
                        return;
                    };
                    let start = tokio::time::Instant::now() + Duration::from_secs(15);
                    let snapshot = loop {
                        if let Some((_owner, reader, _writer, _store)) =
                            test_support::take_integration_runtime_snapshot()
                        {
                            break Some(reader);
                        }
                        if tokio::time::Instant::now() >= start {
                            break None;
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    };
                    let Some(reader) = snapshot else {
                        write_integration_frame(&format!("QVI\t{id}\tPIN\tERR\tNO_RUNTIME"));
                        return;
                    };
                    match reader.pin(assignment).await {
                        Ok(pin) => {
                            let target = integration_target_token_reader(Some(pin.target()));
                            pins.lock().expect("pin map").insert(token, pin);
                            write_integration_frame(&format!("QVI\t{id}\tPIN\tOK\t{target}"));
                        }
                        Err(error) => {
                            let token = integration_error_token(format!("{error:?}"));
                            write_integration_frame(&format!("QVI\t{id}\tPIN\tERR\t{token}"));
                        }
                    }
                });
            }
            Some("SEARCH") => {
                let token = parts.get(2).copied().unwrap_or("");
                let term = parts.get(3).copied().unwrap_or("");
                let guard = pins.lock().expect("pin map");
                let frame = match guard.get(token) {
                    Some(pin) => match pin.snapshot() {
                        Some(snapshot) => {
                            let keys = search_keys(snapshot, term);
                            format!("QVI\t{id}\tSEARCH\tOK\t{}\t{}", keys.len(), keys.join(","))
                        }
                        None => format!("QVI\t{id}\tSEARCH\tOK\t0\t"),
                    },
                    None => format!("QVI\t{id}\tSEARCH\tERR\tNO_PIN"),
                };
                drop(guard);
                write_integration_frame(&frame);
            }
            Some("UNPIN") => {
                let token = parts.get(2).copied().unwrap_or("");
                let removed = pins.lock().expect("pin map").remove(token);
                write_integration_frame(&format!(
                    "QVI\t{id}\tUNPIN\t{}",
                    if removed.is_some() { "OK" } else { "ERR" }
                ));
            }
            Some("MUTATE") => {
                let parsed = integration_assignment_args(&parts, 2);
                let key = parts.get(6).copied().unwrap_or("").to_owned();
                let body = parts.get(7).copied().unwrap_or("").to_owned();
                tokio::spawn(async move {
                    let Some((shard, node_value, incarnation, revision)) = parsed else {
                        write_integration_frame(&format!("QVI\t{id}\tMUTATE\tERR\tINVALID"));
                        return;
                    };
                    let Some(assignment) = integration_assignment(
                        AssignmentRole::WriterIntent,
                        shard,
                        node_value,
                        incarnation,
                        revision,
                    ) else {
                        write_integration_frame(&format!("QVI\t{id}\tMUTATE\tERR\tINVALID"));
                        return;
                    };
                    let start = tokio::time::Instant::now() + Duration::from_secs(15);
                    let snapshot = loop {
                        if let Some((_owner, _reader, writer, _store)) =
                            test_support::take_integration_runtime_snapshot()
                        {
                            break Some(writer);
                        }
                        if tokio::time::Instant::now() >= start {
                            break None;
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    };
                    let Some(writer) = snapshot else {
                        write_integration_frame(&format!("QVI\t{id}\tMUTATE\tERR\tNO_RUNTIME"));
                        return;
                    };
                    let batch = if key.is_empty() {
                        None
                    } else {
                        Some(integration_insert_batch(&key, &body))
                    };
                    match writer.operate_write(assignment, batch).await {
                        Ok(WriterOperationOutcome::Confirmed {
                            generation,
                            publication_id: _,
                        }) => write_integration_frame(&format!(
                            "QVI\t{id}\tMUTATE\tOK\tCONFIRMED\t{generation}"
                        )),
                        Ok(WriterOperationOutcome::NoChange) => {
                            write_integration_frame(&format!("QVI\t{id}\tMUTATE\tOK\tNOCHANGE"))
                        }
                        Ok(WriterOperationOutcome::ReconciledCurrent { generation, .. }) => {
                            write_integration_frame(&format!(
                                "QVI\t{id}\tMUTATE\tOK\tRECONCILED_CURRENT\t{generation}"
                            ))
                        }
                        Ok(WriterOperationOutcome::ReconciledHistorical { generation, .. }) => {
                            write_integration_frame(&format!(
                                "QVI\t{id}\tMUTATE\tOK\tRECONCILED_HISTORICAL\t{generation}"
                            ))
                        }
                        Ok(WriterOperationOutcome::Conflict { winner_generation }) => {
                            write_integration_frame(&format!(
                                "QVI\t{id}\tMUTATE\tOK\tCONFLICT\t{winner_generation}"
                            ))
                        }
                        Ok(WriterOperationOutcome::Rejected) => {
                            write_integration_frame(&format!("QVI\t{id}\tMUTATE\tOK\tREJECTED"))
                        }
                        Ok(WriterOperationOutcome::OutcomeUnknown) => {
                            write_integration_frame(&format!("QVI\t{id}\tMUTATE\tOK\tUNKNOWN"))
                        }
                        Err(error) => {
                            let token = integration_writer_error_token(error);
                            write_integration_frame(&format!("QVI\t{id}\tMUTATE\tERR\t{token}"));
                        }
                    }
                });
            }
            Some("CANCEL_READER") => {
                let parsed = integration_assignment_args(&parts, 2);
                let frame = (|| -> Option<String> {
                    let (shard, node_value, incarnation, revision) = parsed?;
                    let assignment = integration_assignment(
                        AssignmentRole::Reader,
                        shard,
                        node_value,
                        incarnation,
                        revision,
                    )?;
                    let (_owner, reader, _writer, _store) =
                        test_support::take_integration_runtime_snapshot()?;
                    Some(match reader.cancel(assignment) {
                        Ok(()) => format!("QVI\t{id}\tCANCEL_READER\tOK"),
                        Err(error) => format!(
                            "QVI\t{id}\tCANCEL_READER\tERR\t{}",
                            integration_error_token(format!("{error:?}"))
                        ),
                    })
                })()
                .unwrap_or_else(|| format!("QVI\t{id}\tCANCEL_READER\tERR\tINVALID"));
                write_integration_frame(&frame);
            }
            Some("FAIL_CLEANUP") => {
                let kind = parts.get(2).copied().unwrap_or("");
                let ok = test_support::take_integration_runtime_snapshot().is_some_and(
                    |(_owner, reader, writer, _store)| {
                        if kind == "writer" {
                            writer.fail_next_cleanup();
                            true
                        } else if kind == "reader" {
                            let count = parts
                                .get(3)
                                .and_then(|value| value.parse::<u32>().ok())
                                .unwrap_or(1);
                            if count > 1 {
                                reader.fail_next_cleanups(count);
                            } else {
                                reader.fail_next_cleanup();
                            }
                            true
                        } else {
                            false
                        }
                    },
                );
                write_integration_frame(&format!(
                    "QVI\t{id}\tFAIL_CLEANUP\t{}",
                    if ok { "OK" } else { "ERR" }
                ));
            }
            Some("CLEAR_CLEANUP") => {
                let kind = parts.get(2).copied().unwrap_or("");
                let ok = test_support::take_integration_runtime_snapshot().is_some_and(
                    |(_owner, reader, _writer, _store)| {
                        if kind == "writer" {
                            true
                        } else if kind == "reader" {
                            reader.clear_cleanup_failures();
                            true
                        } else {
                            false
                        }
                    },
                );
                write_integration_frame(&format!(
                    "QVI\t{id}\tCLEAR_CLEANUP\t{}",
                    if ok { "OK" } else { "ERR" }
                ));
            }
            Some("RETRY_CLEANUP") => {
                let kind = parts.get(2).copied().unwrap_or("").to_owned();
                let parsed = integration_assignment_args(&parts, 3);
                let frame = (|| -> Option<String> {
                    let (shard, node_value, incarnation, revision) = parsed?;
                    let assignment = integration_assignment(
                        if kind == "writer" {
                            AssignmentRole::WriterIntent
                        } else {
                            AssignmentRole::Reader
                        },
                        shard,
                        node_value,
                        incarnation,
                        revision,
                    )?;
                    let (_owner, reader, writer, _store) =
                        test_support::take_integration_runtime_snapshot()?;
                    let ok = if kind == "writer" {
                        writer.retry_cleanup(assignment).is_ok()
                    } else {
                        reader.retry_cleanup(assignment).is_ok()
                    };
                    Some(format!(
                        "QVI\t{id}\tRETRY_CLEANUP\t{}",
                        if ok { "OK" } else { "ERR" }
                    ))
                })()
                .unwrap_or_else(|| format!("QVI\t{id}\tRETRY_CLEANUP\tERR\tINVALID"));
                write_integration_frame(&frame);
            }
            Some("PAUSE_RECONCILE") => {
                let paused = parts.get(2).copied() == Some("1");
                test_support::set_integration_reconcile_paused(paused);
                write_integration_frame(&format!("QVI\t{id}\tPAUSE_RECONCILE\tOK"));
            }
            Some("OPS") => {
                let role = parts.get(2).copied().unwrap_or("");
                let parsed = integration_assignment_args(&parts, 3);
                let frame = (|| -> Option<String> {
                    let (shard, node_value, incarnation, revision) = parsed?;
                    let assignment = integration_assignment(
                        if role == "writer" {
                            AssignmentRole::WriterIntent
                        } else {
                            AssignmentRole::Reader
                        },
                        shard,
                        node_value,
                        incarnation,
                        revision,
                    )?;
                    let (owner, _reader, _writer, _store) =
                        test_support::take_integration_runtime_snapshot()?;
                    let mut operations = owner.assignment_operations(assignment);
                    operations.sort_by_key(|operation| operation.generation());
                    let rendered: Vec<String> = operations
                        .into_iter()
                        .filter_map(|operation| {
                            let snapshot = owner.operation(operation)?;
                            Some(format!(
                                "{}:{}:{}:{}:{}",
                                snapshot.generation,
                                integration_phase_token(snapshot.phase),
                                u8::from(snapshot.settled),
                                integration_operation_outcome_token(snapshot.outcome),
                                snapshot.pins
                            ))
                        })
                        .collect();
                    Some(format!(
                        "QVI\t{id}\tOPS\tOK\t{}\t{}",
                        rendered.len(),
                        rendered.join(",")
                    ))
                })()
                .unwrap_or_else(|| format!("QVI\t{id}\tOPS\tERR\tINVALID"));
                write_integration_frame(&frame);
            }
            Some("READ_FAILURE") => {
                let role = parts.get(2).copied().unwrap_or("");
                let parsed = integration_assignment_args(&parts, 3);
                let frame = (|| -> Option<String> {
                    let (shard, node_value, incarnation, revision) = parsed?;
                    let assignment = integration_assignment(
                        if role == "writer" {
                            AssignmentRole::WriterIntent
                        } else {
                            AssignmentRole::Reader
                        },
                        shard,
                        node_value,
                        incarnation,
                        revision,
                    )?;
                    let (_owner, reader, _writer, _store) =
                        test_support::take_integration_runtime_snapshot()?;
                    Some(match reader.last_failure_for_test(assignment) {
                        Some((sequence, error)) => format!(
                            "QVI\t{id}\tREAD_FAILURE\tOK\t{sequence}\t{}",
                            integration_reader_error_token(error)
                        ),
                        None => format!("QVI\t{id}\tREAD_FAILURE\tNONE"),
                    })
                })()
                .unwrap_or_else(|| format!("QVI\t{id}\tREAD_FAILURE\tERR\tINVALID"));
                write_integration_frame(&frame);
            }
            Some("HOSTOBS") => {
                let observation = test_support::integration_host_observation();
                write_integration_frame(&format!(
                    "QVI\t{id}\tHOSTOBS\tOK\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                    u8::from(observation.paused),
                    u8::from(observation.gate_engaged),
                    observation.control_view_attempts,
                    observation.control_view_completions,
                    observation.control_connect_attempts,
                    observation.control_physical_dials,
                    observation.reconcile_attempts,
                    observation.reconcile_completions,
                    observation.authority_channels,
                    observation.cycles,
                    observation.report_attempts,
                ));
            }
            Some("ARM_BEFORE_DISPATCH") => {
                let marker = parts.get(2).copied().unwrap_or("").to_owned();
                let release = parts.get(3).copied().unwrap_or("").to_owned();
                let frame = if let Some((_owner, reader, _writer, _store)) =
                    test_support::take_integration_runtime_snapshot()
                {
                    if marker.is_empty() || release.is_empty() {
                        format!("QVI\t{id}\tARM_BEFORE_DISPATCH\tERR\tINVALID")
                    } else {
                        let marker = PathBuf::from(marker);
                        let release = PathBuf::from(release);
                        reader.set_transition_probes(TransitionProbes {
                            before_dispatch: Some(Box::new(move || {
                                std::fs::write(&marker, b"reached")
                                    .expect("write before-dispatch marker");
                                while !release.exists() {
                                    std::thread::sleep(Duration::from_millis(10));
                                }
                            })),
                            ..TransitionProbes::default()
                        });
                        format!("QVI\t{id}\tARM_BEFORE_DISPATCH\tOK")
                    }
                } else {
                    format!("QVI\t{id}\tARM_BEFORE_DISPATCH\tERR\tNO_RUNTIME")
                };
                write_integration_frame(&frame);
            }
            Some("ADMIT_PROVISIONAL") => {
                let role = parts.get(2).copied().unwrap_or("");
                let parsed = integration_assignment_args(&parts, 3);
                let frame = if let Some((shard, node_value, incarnation, revision)) = parsed {
                    if let Some(assignment) = integration_assignment(
                        if role == "writer" {
                            AssignmentRole::WriterIntent
                        } else {
                            AssignmentRole::Reader
                        },
                        shard,
                        node_value,
                        incarnation,
                        revision,
                    ) {
                        if let Some((owner, _reader, _writer, _store)) =
                            test_support::take_integration_runtime_snapshot()
                        {
                            match owner.admit_provisional_operation(assignment) {
                                Ok(AdmitOutcome::Admitted(operation)) => format!(
                                    "QVI\t{id}\tADMIT\tOK\tADMITTED\t{}",
                                    operation.generation()
                                ),
                                Ok(AdmitOutcome::Coalesced(operation)) => format!(
                                    "QVI\t{id}\tADMIT\tOK\tCOALESCED\t{}",
                                    operation.generation()
                                ),
                                Err(error) => format!(
                                    "QVI\t{id}\tADMIT\tERR\t{}",
                                    integration_local_error_token(error)
                                ),
                            }
                        } else {
                            format!("QVI\t{id}\tADMIT\tERR\tNO_RUNTIME")
                        }
                    } else {
                        format!("QVI\t{id}\tADMIT\tERR\tINVALID")
                    }
                } else {
                    format!("QVI\t{id}\tADMIT\tERR\tINVALID")
                };
                write_integration_frame(&frame);
            }
            _ => write_integration_frame(&format!("QVI\t{id}\tUNKNOWN")),
        }
    }
}

async fn run_integration_i_child_host() {
    let raw_config = std::env::var("QUERVANT_HOST_SELF_CONFIG").expect("child config path");
    let config = PathBuf::from(raw_config);
    let block = std::env::var("QUERVANT_HOST_INTEGRATION_BLOCK_RECONCILE")
        .ok()
        .map(PathBuf::from);
    let hooks = Arc::new(test_support::HostTestHooks::new(None, block));
    test_support::install(Arc::clone(&hooks));
    let mut updates = hooks.subscribe();
    let monitor = tokio::spawn(async move {
        while updates.changed().await.is_ok() {
            let snapshot = *updates.borrow();
            if let Some(snapshot) = snapshot {
                write_integration_frame(&snapshot.to_frame());
            }
        }
    });
    let pins: Arc<StdMutex<HashMap<String, ReaderPin<ScopedObjectStore<S3ObjectStore>>>>> =
        Arc::new(StdMutex::new(HashMap::new()));
    let command_task = tokio::spawn(integration_command_loop(pins));
    let shutdown = CancellationToken::new();
    let signal_shutdown = shutdown.clone();
    tokio::spawn(async move {
        crate::host::wait_for_shutdown_signal(signal_shutdown).await;
    });
    let result = crate::host::run_search_node(&config, shutdown).await;
    command_task.abort();
    test_support::clear();
    monitor.abort();
    match result {
        Ok(()) => write_integration_frame("QVDONE\tOK"),
        Err(error) => write_integration_frame(&format!("QVDONE\t{}", error.code())),
    }
    assert!(
        result.is_ok(),
        "integration child host shutdown failed: {result:?}"
    );
    std::process::exit(0);
}

async fn run_integration_i_child_coordinator() {
    let raw_config =
        std::env::var("QUERVANT_HOST_SELF_CONFIG").expect("coordinator child config path");
    let config = PathBuf::from(raw_config);
    // The test-only activation domain accounting is thread-local. Run the
    // in-process coordinator on one dedicated runtime thread so its futures
    // never migrate between worker threads while the real activation path runs.
    let result = tokio::task::spawn_blocking(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("coordinator child runtime");
        runtime.block_on(async move {
            let hooks = Arc::new(test_support::HostTestHooks::new(None, None));
            test_support::install(Arc::clone(&hooks));
            let monitor = tokio::spawn(async move {
                loop {
                    let frame = test_support::next_instruction_frame().await;
                    write_integration_frame(&frame);
                }
            });
            let shutdown = CancellationToken::new();
            let signal_shutdown = shutdown.clone();
            tokio::spawn(async move {
                crate::host::wait_for_shutdown_signal(signal_shutdown).await;
            });
            let result = crate::host::run_coordinator(&config, shutdown).await;
            test_support::clear();
            monitor.abort();
            result
        })
    })
    .await
    .expect("coordinator child runtime join");
    match result {
        Ok(()) => write_integration_frame("QVDONE\tOK"),
        Err(error) => write_integration_frame(&format!("QVDONE\t{}", error.code())),
    }
    assert!(
        result.is_ok(),
        "integration child coordinator shutdown failed: {result:?}"
    );
    std::process::exit(0);
}

fn spawn_integration_node(full_case: &str, config: &Path, extra_env: &[(&str, &str)]) -> SelfChild {
    SelfChild::spawn(full_case, INTEGRATION_SELF_MODE, config, extra_env)
}

fn spawn_integration_coordinator(full_case: &str, config: &Path) -> SelfChild {
    SelfChild::spawn(full_case, INTEGRATION_COORDINATOR_SELF_MODE, config, &[])
}

async fn integration_command(child: &mut SelfChild, id: u64, command: &str) -> Vec<String> {
    child.send_line(&format!("{id}\t{command}")).await;
    let prefix = format!("QVI\t{id}\t");
    let line = child
        .next_prefixed_line(&prefix, Duration::from_secs(90))
        .await;
    line.split('\t').map(str::to_owned).collect()
}

async fn integration_mutate(
    child: &mut SelfChild,
    id: u64,
    assignment: Assignment,
    key: &str,
    body: &str,
) -> Vec<String> {
    integration_command(
        child,
        id,
        &format!(
            "MUTATE\t{}\t{}\t{}\t{}\t{key}\t{body}",
            assignment.shard().shard(),
            assignment.node_id().get(),
            assignment.incarnation().get(),
            assignment.assignment_revision().get(),
        ),
    )
    .await
}

async fn integration_pin(
    child: &mut SelfChild,
    id: u64,
    token: &str,
    assignment: Assignment,
) -> Vec<String> {
    integration_command(
        child,
        id,
        &format!(
            "PIN\t{token}\t{}\t{}\t{}\t{}",
            assignment.shard().shard(),
            assignment.node_id().get(),
            assignment.incarnation().get(),
            assignment.assignment_revision().get(),
        ),
    )
    .await
}

async fn integration_search(
    child: &mut SelfChild,
    id: u64,
    token: &str,
    term: &str,
) -> Vec<String> {
    integration_command(child, id, &format!("SEARCH\t{token}\t{term}")).await
}

async fn integration_unpin(child: &mut SelfChild, id: u64, token: &str) -> Vec<String> {
    integration_command(child, id, &format!("UNPIN\t{token}")).await
}

async fn integration_status(
    child: &mut SelfChild,
    id: u64,
    role: &str,
    assignment: Assignment,
) -> Vec<String> {
    integration_command(
        child,
        id,
        &format!(
            "STATUS\t{role}\t{}\t{}\t{}\t{}",
            assignment.shard().shard(),
            assignment.node_id().get(),
            assignment.incarnation().get(),
            assignment.assignment_revision().get(),
        ),
    )
    .await
}

#[derive(Debug)]
struct IntegrationStat {
    records: usize,
    queued: usize,
    unsettled: usize,
    pins: u32,
    predispatch: u32,
    active: u32,
    tasks_started: u64,
    released: u64,
    peak_reader_slots: u64,
    peak_writer_slots: u64,
    peak_materialization_slots: u64,
    peak_memory_mib: u64,
    peak_workspace_mib: u64,
    held_reader_slots: u64,
    held_writer_slots: u64,
    held_materialization_slots: u64,
    held_memory_mib: u64,
    held_workspace_mib: u64,
    reader_core_opens: u64,
    reader_qpub_reads: u64,
    reader_evidence: u64,
    writer_core_opens: u64,
    writer_qpub_reads: u64,
    writer_evidence: u64,
    writer_confirmations: u64,
    reader_clean: bool,
    writer_clean: bool,
    admission_closed: bool,
    cleanup_pending: bool,
    reader_records: usize,
    writer_records: usize,
    lifecycle_observed: u64,
    lifecycle_pre_dispatch: u64,
}

fn parse_stat(fields: &[String]) -> IntegrationStat {
    assert_eq!(
        fields.get(2).map(String::as_str),
        Some("STAT"),
        "{fields:?}"
    );
    assert_eq!(fields.get(3).map(String::as_str), Some("OK"), "{fields:?}");
    let n = |index: usize| -> u64 { fields[index + 4].parse().expect("stat integer") };
    IntegrationStat {
        records: n(0) as usize,
        queued: n(1) as usize,
        unsettled: n(2) as usize,
        pins: n(3) as u32,
        predispatch: n(4) as u32,
        active: n(5) as u32,
        tasks_started: n(6),
        released: n(7),
        peak_reader_slots: n(8),
        peak_writer_slots: n(9),
        peak_materialization_slots: n(10),
        peak_memory_mib: n(11),
        peak_workspace_mib: n(12),
        held_reader_slots: n(13),
        held_writer_slots: n(14),
        held_materialization_slots: n(15),
        held_memory_mib: n(16),
        held_workspace_mib: n(17),
        reader_core_opens: n(18),
        reader_qpub_reads: n(19),
        reader_evidence: n(20),
        writer_core_opens: n(21),
        writer_qpub_reads: n(22),
        writer_evidence: n(23),
        writer_confirmations: n(24),
        reader_clean: n(25) != 0,
        writer_clean: n(26) != 0,
        admission_closed: n(27) != 0,
        cleanup_pending: n(28) != 0,
        reader_records: n(29) as usize,
        writer_records: n(30) as usize,
        lifecycle_observed: n(31),
        lifecycle_pre_dispatch: n(32),
    }
}

async fn integration_stat(child: &mut SelfChild, id: u64) -> IntegrationStat {
    let fields = integration_command(child, id, "STAT").await;
    parse_stat(&fields)
}

#[derive(Clone, Debug)]
struct IntegrationOperation {
    generation: u64,
    phase: String,
    settled: bool,
    outcome: String,
    pins: u32,
}

async fn integration_ops(
    child: &mut SelfChild,
    id: u64,
    role: &str,
    assignment: Assignment,
) -> Vec<IntegrationOperation> {
    let fields = integration_command(
        child,
        id,
        &format!(
            "OPS\t{role}\t{}\t{}\t{}\t{}",
            assignment.shard().shard(),
            assignment.node_id().get(),
            assignment.incarnation().get(),
            assignment.assignment_revision().get(),
        ),
    )
    .await;
    assert_eq!(fields.get(2).map(String::as_str), Some("OPS"), "{fields:?}");
    assert_eq!(fields.get(3).map(String::as_str), Some("OK"), "{fields:?}");
    let count: usize = fields[4].parse().expect("operation count");
    let raw = fields.get(5).map(String::as_str).unwrap_or("");
    let operations: Vec<IntegrationOperation> = if raw.is_empty() {
        Vec::new()
    } else {
        raw.split(',')
            .map(|token| {
                let parts: Vec<&str> = token.split(':').collect();
                assert_eq!(parts.len(), 5, "operation token {token:?}");
                IntegrationOperation {
                    generation: parts[0].parse().expect("operation generation"),
                    phase: parts[1].to_owned(),
                    settled: match parts[2] {
                        "0" => false,
                        "1" => true,
                        other => panic!("invalid settled token {other:?}"),
                    },
                    outcome: parts[3].to_owned(),
                    pins: parts[4].parse().expect("operation pins"),
                }
            })
            .collect()
    };
    assert_eq!(operations.len(), count, "{fields:?}");
    operations
}

async fn integration_read_failure(
    child: &mut SelfChild,
    id: u64,
    assignment: Assignment,
) -> Option<(u64, String)> {
    let fields = integration_command(
        child,
        id,
        &format!(
            "READ_FAILURE\treader\t{}\t{}\t{}\t{}",
            assignment.shard().shard(),
            assignment.node_id().get(),
            assignment.incarnation().get(),
            assignment.assignment_revision().get(),
        ),
    )
    .await;
    assert_eq!(
        fields.get(2).map(String::as_str),
        Some("READ_FAILURE"),
        "{fields:?}"
    );
    if fields.get(3).map(String::as_str) == Some("NONE") {
        return None;
    }
    assert_eq!(fields.get(3).map(String::as_str), Some("OK"), "{fields:?}");
    Some((
        fields[4].parse().expect("failure sequence"),
        fields[5].clone(),
    ))
}

#[derive(Clone, Copy, Debug)]
struct IntegrationHostObs {
    paused: bool,
    gate_engaged: bool,
    control_view_attempts: u64,
    control_view_completions: u64,
    control_connect_attempts: u64,
    control_physical_dials: u64,
    reconcile_attempts: u64,
    reconcile_completions: u64,
    authority_channels: u64,
    cycles: u64,
    report_attempts: u64,
}

async fn integration_host_obs(child: &mut SelfChild, id: u64) -> IntegrationHostObs {
    let fields = integration_command(child, id, "HOSTOBS").await;
    assert_eq!(
        fields.get(2).map(String::as_str),
        Some("HOSTOBS"),
        "{fields:?}"
    );
    assert_eq!(fields.get(3).map(String::as_str), Some("OK"), "{fields:?}");
    let n = |index: usize| -> u64 { fields[index].parse().expect("host observation integer") };
    IntegrationHostObs {
        paused: n(4) != 0,
        gate_engaged: n(5) != 0,
        control_view_attempts: n(6),
        control_view_completions: n(7),
        control_connect_attempts: n(8),
        control_physical_dials: n(9),
        reconcile_attempts: n(10),
        reconcile_completions: n(11),
        authority_channels: n(12),
        cycles: n(13),
        report_attempts: n(14),
    }
}

async fn wait_cycle_after(child: &mut SelfChild, minimum: u64) -> test_support::HostCycleSnapshot {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(35);
    loop {
        let line = child
            .next_prefixed_line("QVCYCLE", Duration::from_secs(30))
            .await;
        let snapshot = test_support::HostCycleSnapshot::parse_frame(&line)
            .expect("valid integration cycle frame");
        if snapshot.cycles >= minimum {
            return snapshot;
        }
        assert!(tokio::time::Instant::now() < deadline, "cycle timeout");
    }
}

async fn observed_cycles(child: &mut SelfChild) -> u64 {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(35);
    loop {
        let line = child
            .next_prefixed_line("QVCYCLE", Duration::from_secs(30))
            .await;
        let snapshot = test_support::HostCycleSnapshot::parse_frame(&line)
            .expect("valid integration cycle frame");
        if snapshot.cycles >= 1 && snapshot.membership_completions >= 1 {
            return snapshot.cycles;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "initial cycle timeout"
        );
    }
}

fn live_key_for(node_id: NodeId) -> Vec<u8> {
    crate::control::live_key(node_id)
}

fn decode_live_record(
    rig: &ParentRig,
    records: &BTreeMap<Vec<u8>, RawRecord>,
    node_id: NodeId,
) -> crate::control::types::LiveRecord {
    let key = live_key_for(node_id);
    let record = records.get(&key).expect("raw live record");
    crate::control::decode_live(&record.value, cid().as_bytes(), rig.cluster().native())
        .expect("canonical live record")
}

fn reader_report_count(
    reports: &[crate::control::types::StoredReport],
    shard_number: u32,
    revision: u64,
) -> usize {
    reports
        .iter()
        .filter(|report| {
            report.index_id == index_id()
                && report.shard == shard_number
                && report.assignment_rev.get() == revision
        })
        .count()
}

fn report_has_ready_for_generation(
    reports: &[crate::control::types::StoredReport],
    shard_number: u32,
    generation: u64,
) -> bool {
    reports.iter().any(|report| {
        report.index_id == index_id()
            && report.shard == shard_number
            && matches!(
                report.report,
                crate::control::ReaderReport::ReportedReady {
                    generation: report_generation,
                    ..
                } if report_generation == generation
            )
    })
}

fn report_has_released(reports: &[crate::control::types::StoredReport], shard_number: u32) -> bool {
    reports.iter().any(|report| {
        report.index_id == index_id()
            && report.shard == shard_number
            && matches!(report.report, crate::control::ReaderReport::Released)
    })
}

async fn integration_assignments_for(
    rig: &ParentRig,
    node_id: NodeId,
    incarnation: Incarnation,
) -> Vec<(Assignment, Assignment)> {
    let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
        .view()
        .await
        .expect("control view");
    let managed = view
        .managed()
        .iter()
        .find(|managed| managed.index_id() == index_id())
        .expect("managed index");
    (0..2u32)
        .map(|ordinal| {
            let shard = managed
                .shards()
                .iter()
                .find(|entry| entry.shard() == shard_id(ordinal))
                .expect("managed shard");
            let writer = shard
                .writer()
                .filter(|a| a.node_id() == node_id && a.incarnation() == incarnation)
                .expect("writer assignment");
            let reader = shard
                .readers()
                .iter()
                .map(|entry| *entry.assignment())
                .find(|a| a.node_id() == node_id && a.incarnation() == incarnation)
                .expect("reader assignment");
            (writer, reader)
        })
        .collect()
}

async fn wait_assignments_for_node(
    rig: &ParentRig,
    coord: &mut Coordinator,
    node_id: NodeId,
    incarnation: Incarnation,
) -> Vec<(Assignment, Assignment)> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(40);
    loop {
        let _ = coord.tick().await;
        let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
            .view()
            .await
            .expect("control view");
        let Some(managed) = view
            .managed()
            .iter()
            .find(|managed| managed.index_id() == index_id())
        else {
            assert!(
                tokio::time::Instant::now() < deadline,
                "managed index timeout"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let mut pairs = Vec::new();
        for ordinal in 0..2u32 {
            let Some(shard) = managed
                .shards()
                .iter()
                .find(|entry| entry.shard() == shard_id(ordinal))
            else {
                pairs.clear();
                break;
            };
            let writer = shard
                .writer()
                .filter(|a| a.node_id() == node_id && a.incarnation() == incarnation);
            let reader = shard
                .readers()
                .iter()
                .map(|entry| *entry.assignment())
                .find(|a| a.node_id() == node_id && a.incarnation() == incarnation);
            if let (Some(writer), Some(reader)) = (writer, reader) {
                pairs.push((writer, reader));
            } else {
                pairs.clear();
                break;
            }
        }
        if pairs.len() == 2 {
            return pairs;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "desired assignments timeout for node {node_id:?} incarnation {incarnation:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn wait_reader_report_shard(
    rig: &ParentRig,
    shard: LogicalShardId,
    is_writer: bool,
    node_id: NodeId,
    incarnation: Incarnation,
    revision: Option<u64>,
    predicate: impl Fn(ObservedReader) -> bool,
    label: &str,
) -> ObservedReader {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(35);
    loop {
        let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
            .view()
            .await
            .expect("control view");
        let observed = view
            .managed()
            .iter()
            .find(|managed| managed.index_id() == index_id())
            .and_then(|managed| {
                managed
                    .shards()
                    .iter()
                    .find(|entry| entry.shard() == shard)
                    .and_then(|entry| {
                        entry.readers().iter().find_map(|reader| {
                            let assignment = *reader.assignment();
                            (assignment.node_id() == node_id
                                && assignment.incarnation() == incarnation
                                && revision.is_none_or(|value| {
                                    assignment.assignment_revision().get() == value
                                }))
                            .then_some(reader.observed())
                        })
                    })
            })
            .unwrap_or(ObservedReader::NotObserved);
        let _ = is_writer;
        if predicate(observed) {
            return observed;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{label}: last observed {observed:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn wait_probe_reader(
    rig: &ParentRig,
    transport: &Arc<LifecycleTransport>,
    assignment: Assignment,
    predicate: impl Fn(&SlotProbeResult) -> bool,
    label: &str,
) -> SlotProbeResult {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(35);
    loop {
        let result = transport
            .reader_slot_probe()
            .probe(
                &SlotProbeRequest::new(rig.cluster().native(), assignment, None)
                    .expect("probe request"),
            )
            .await;
        if predicate(&result) {
            return result;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{label}: last probe {result:?}"
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

struct WriterDiagnostics<'a> {
    phase: &'static str,
    node: &'a mut SelfChild,
    proxy: &'a control_proxy::Proxy,
}

fn writer_snapshot(command: &str, reply: &str) -> Option<serde_json::Value> {
    use serde_json::json;

    let fields: Vec<_> = reply.trim_end().split('\t').collect();
    if fields.get(2) != Some(&command) || fields.get(3) != Some(&"OK") {
        return None;
    }
    let number = |i: usize| fields.get(i)?.parse::<u64>().ok();
    match command {
        "STAT" if fields.len() == 37 => Some(json!({
            "kind": "service", "observed": number(35)?, "predispatch": number(36)?,
            "writer_opens": number(25)?, "qpub_reads": number(26)?, "evidence": number(27)?,
            "admission_closed": number(31)?, "cleanup_pending": number(32)?,
            "unsettled": number(6)?,
        })),
        "HOSTOBS" if fields.len() == 15 => Some(json!({
            "kind": "host", "paused": number(4)?, "gated": number(5)?,
            "views": number(6)?, "views_done": number(7)?,
            "control_connects": number(8)?, "dials": number(9)?,
            "reconciles": number(10)?, "reconciles_done": number(11)?,
            "cycles": number(13)?, "reports": number(14)?,
        })),
        "STATUS" if fields.len() == 7 => {
            let state = fields[4];
            if !matches!(
                state,
                "READY" | "EMPTY" | "OPENING" | "DRAINING" | "RELEASED" | "UNAVAILABLE"
            ) {
                return None;
            }
            let (target, generation) = match fields[6] {
                "NONE" => ("NONE", 0),
                "EMPTY" => ("EMPTY", 0),
                token => {
                    let generation = token.strip_prefix("COMMITTED:")?.parse::<u64>().ok()?;
                    ("COMMITTED", generation)
                }
            };
            Some(json!({
                "kind": "writer", "state": state, "operation": number(5)?,
                "target": target, "generation": generation,
            }))
        }
        _ => None,
    }
}

// These read-only frames share a single budget AFTER the failed wait. Neither
// a missing child nor a late recovery can change the original assertion.
async fn snapshot_after_timeout(node: &mut SelfChild, assignment: Assignment) {
    use crate::test_diagnostics::record;
    use serde_json::json;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    let status = format!(
        "STATUS\twriter\t{}\t{}\t{}\t{}",
        assignment.shard().shard(),
        assignment.node_id().get(),
        assignment.incarnation().get(),
        assignment.assignment_revision().get(),
    );
    for (id, frame) in [
        (82001, "STAT"),
        (82002, "HOSTOBS"),
        (82003, status.as_str()),
    ] {
        let command = frame.split('\t').next().unwrap_or_default();
        let issue = |reason: &str| {
            record(json!({"kind": "child", "command": command, "issue": reason}));
        };
        let line = format!("{id}\t{frame}");
        if node.send_line_at(&line, deadline).await.is_err() {
            issue("send_failed");
            break;
        }
        let prefix = format!("QVI\t{id}\t");
        let Ok(reply) = node.next_prefixed_line_result_at(&prefix, deadline).await else {
            issue("missing_reply");
            break;
        };
        if let Some(event) = writer_snapshot(command, &reply) {
            record(event);
        } else {
            issue("invalid_reply");
        }
    }
}

#[test]
fn writer_snapshot_requires_known_states_and_numeric_fields() {
    let snapshot = writer_snapshot("STATUS", "QVI\t1\tSTATUS\tOK\tOPENING\t2\tCOMMITTED:3");
    assert_eq!(
        snapshot,
        Some(serde_json::json!({
            "kind": "writer", "state": "OPENING", "operation": 2,
            "target": "COMMITTED", "generation": 3,
        }))
    );
    for line in [
        "QVI\t1\tSTATUS\tOK\tprivate\t2\tNONE",
        "QVI\t1\tSTATUS\tOK\tEMPTY\tprivate\tNONE",
        "QVI\t1\tSTATUS\tOK\tEMPTY\t2\tCOMMITTED:private",
        "QVI\t1\tSTATUS\tERR",
    ] {
        assert!(writer_snapshot("STATUS", line).is_none());
    }
}

async fn wait_probe_writer(
    rig: &ParentRig,
    transport: &Arc<LifecycleTransport>,
    assignment: Assignment,
    predicate: impl Fn(&crate::control::lifecycle::LifecycleResult) -> bool,
    label: &str,
    diagnostics: Option<WriterDiagnostics<'_>>,
) -> crate::control::lifecycle::LifecycleResult {
    use crate::control::lifecycle::LifecycleResult as Probe;
    use crate::rpc::client::{CallError, TransportFailure};
    use crate::test_diagnostics::record;
    use serde_json::json;

    let cancel = CancellationToken::new();
    let request =
        crate::control::lifecycle::LifecycleRequest::new(rig.cluster().native(), assignment, None)
            .expect("writer request");
    let lookups = transport.lookup_count();
    let calls = transport.call_count();
    let connects = transport.connect_count();
    let attempts = transport.connect_attempt_count();
    let traffic = |d: &WriterDiagnostics<'_>| {
        d.proxy
            .client_bytes_forwarded()
            .saturating_add(d.proxy.server_bytes_forwarded())
    };
    let before = diagnostics.as_ref().map_or(0, traffic);
    let (mut probes, mut unavailable, mut errors) = (0_u32, 0_u32, 0_u32);
    let (mut last_error, mut domain, mut grpc) = ("none", 0, 0);
    let start = tokio::time::Instant::now();
    let deadline = start + Duration::from_secs(35);
    loop {
        let raw = transport
            .observe_writer(&request, Duration::from_secs(5), &cancel)
            .await;
        probes += 1;
        let last = match &raw {
            Ok(Probe::Unavailable) => {
                unavailable += 1;
                "unavailable"
            }
            Ok(Probe::WriterEmpty(_)) => "writer_empty",
            Ok(Probe::WriterCommitted(_)) => "writer_committed",
            Ok(Probe::ReaderEmpty(_)) => "reader_empty",
            Ok(Probe::ReaderCommitted(_)) => "reader_committed",
            Ok(Probe::Released { .. }) => "released",
            Err(error) => {
                errors += 1;
                domain = error.domain_code().as_u32();
                grpc = 0;
                last_error = match error {
                    CallError::LocalValidation(_) => "local",
                    CallError::Remote(_) => "remote",
                    CallError::ProtocolViolation(_) => "protocol",
                    CallError::Transport(failure) => match failure {
                        TransportFailure::Connect => "connect",
                        TransportFailure::TlsOrConnect => "tls_or_connect",
                        TransportFailure::Deadline => "deadline",
                        TransportFailure::Closed => "closed",
                        TransportFailure::Status(code) => {
                            grpc = *code as i32;
                            "grpc_status"
                        }
                    },
                };
                "call_error"
            }
        };
        let result = raw.unwrap_or(Probe::Unavailable);
        if predicate(&result) {
            return result;
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            let phase = diagnostics.as_ref().map_or("other_writer", |d| d.phase);
            record(json!({
                "kind": "probe", "phase": phase, "last": last, "attempts": probes,
                "unavailable": unavailable, "elapsed_ms": now.duration_since(start).as_millis(),
                "errors": errors, "last_error": last_error, "domain": domain, "grpc": grpc,
            }));
            record(json!({
                "kind": "transport", "cached": transport.cached_channels(),
                "permits_free": transport.available_calls(),
                "lookups": transport.lookup_count().saturating_sub(lookups),
                "calls": transport.call_count().saturating_sub(calls),
                "attempts": transport.connect_attempt_count().saturating_sub(attempts),
                "connects": transport.connect_count().saturating_sub(connects),
                "control_bytes": diagnostics.as_ref().map(|d| traffic(d).saturating_sub(before)),
            }));
            if let Some(context) = diagnostics {
                snapshot_after_timeout(context.node, assignment).await;
            }
            panic!("{label}: last writer probe {result:?}");
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

fn integration_transport(
    rig: &ParentRig,
    client_leaf: &pki::Leaf,
    client_pin: [u8; 32],
    endpoint_node: NodeId,
    endpoint_incarnation: Incarnation,
    port: u16,
) -> Arc<LifecycleTransport> {
    let client_tls = ClientTlsMaterial::new(
        client_leaf.cert_pem(),
        client_leaf.key_pem(),
        std::fs::read(&rig.cluster().pki.ca).unwrap(),
        "localhost",
    )
    .unwrap();
    let endpoints = vec![
        LifecycleEndpointConfig::new(
            endpoint_node,
            endpoint_incarnation,
            format!("https://127.0.0.1:{port}"),
            client_tls,
            client_pin,
        )
        .unwrap(),
    ];
    let freshness: Arc<dyn EnrollmentFreshness> = Arc::new(
        EtcdEnrollmentFreshness::new(
            crate::control::EtcdFactory::new(rig.cluster().endpoints(&rig.cluster().pki.coord_a)),
            rig.roster.clone(),
        )
        .unwrap(),
    );
    LifecycleTransport::new(
        cid(),
        rig.cluster().native(),
        rig.roster.clone(),
        endpoints,
        freshness,
    )
    .unwrap()
}

fn integration_header(id_byte: u8) -> crate::service::HeaderInput {
    crate::service::HeaderInput {
        request_id: vec![id_byte; 16],
        supported_versions: vec![crate::service::PROTOCOL_V1],
        required_capabilities: vec![crate::service::CAP_OBSERVE_SLOT_V1],
        optional_capabilities: Vec::new(),
        timeout_ms: 5_000,
    }
}

async fn integration_raw_lifecycle_call(
    client: &mut crate::rpc::lifecycle_wire::search_node_lifecycle_client::SearchNodeLifecycleClient<
        tonic::transport::Channel,
    >,
    request: &crate::control::lifecycle::LifecycleRequest,
    id_byte: u8,
) -> Result<crate::rpc::lifecycle_wire::ObserveSlotReply, tonic::Status> {
    let header = integration_header(id_byte);
    let wire = crate::rpc::lifecycle_codec::request_to_wire(&header, request)
        .expect("valid raw lifecycle request");
    let mut tonic_request = tonic::Request::new(wire);
    tonic_request.set_timeout(Duration::from_secs(5));
    client
        .observe_slot(tonic_request)
        .await
        .map(|response| response.into_inner())
}

async fn integration_pinned_lifecycle_channel(
    rig: &ParentRig,
    client_leaf: &pki::Leaf,
    pin: [u8; 32],
    port: u16,
) -> Result<tonic::transport::Channel, String> {
    let tls = ClientTlsMaterial::new(
        client_leaf.cert_pem(),
        client_leaf.key_pem(),
        std::fs::read(&rig.cluster().pki.ca).unwrap(),
        "localhost",
    )
    .unwrap();
    let verifier = tls
        .pinned_server_verifier(pin)
        .expect("valid pinned lifecycle verifier");
    let endpoint = tonic::transport::Endpoint::from_shared(format!("https://127.0.0.1:{port}"))
        .expect("lifecycle endpoint")
        .tls_config_with_verifier(tls.authority_client_tls_config(), verifier)
        .expect("pinned TLS config")
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(5));
    endpoint
        .connect()
        .await
        .map_err(|error| format!("{error:?}"))
}

fn integration_raw_forbidden_reply(status: &tonic::Status, expected_request_id: &[u8]) -> bool {
    use prost::Message;
    if status.code() != tonic::Code::PermissionDenied {
        return false;
    }
    let Ok(detail) = crate::rpc::wire::ErrorDetail::decode(status.details()) else {
        return false;
    };
    detail.code == crate::service::ErrorCode::Forbidden.as_u32()
        && detail.request_id == expected_request_id
}

const FIXTURE_REAP_BOUND: Duration = Duration::from_secs(5);

fn bind_reusable_local_listener(port: u16) -> std::io::Result<tokio::net::TcpListener> {
    let socket = tokio::net::TcpSocket::new_v4()?;
    socket.set_reuseaddr(true)?;
    socket.bind(std::net::SocketAddr::from(([127, 0, 0, 1], port)))?;
    socket.listen(1024)
}

async fn assert_fixture_port_in_use(port: u16) {
    match bind_reusable_local_listener(port) {
        Ok(listener) => {
            let addr = listener.local_addr();
            drop(listener);
            panic!(
                "expected fixture port {port} to be in use while its listener is live, but reusable bind succeeded on {addr:?}"
            );
        }
        Err(error) => assert_eq!(
            error.kind(),
            std::io::ErrorKind::AddrInUse,
            "expected AddrInUse for live fixture port {port}: {error}"
        ),
    }
}

fn bind_reusable_rebound(port: u16, label: &str) -> tokio::net::TcpListener {
    bind_reusable_local_listener(port)
        .unwrap_or_else(|error| panic!("{label} port {port} released for reuse: {error}"))
}

#[derive(Clone, Copy, Debug, Default)]
struct RelayOptions {
    panic_child: bool,
    fail_child: bool,
    cancel_delay: Option<Duration>,
}

struct CountingForwardRelay {
    port: u16,
    accepted: Arc<AtomicU64>,
    forwarded: Arc<AtomicU64>,
    active_children: Arc<AtomicU64>,
    stop: CancellationToken,
    task: tokio::task::JoinHandle<Result<(), String>>,
}

impl CountingForwardRelay {
    async fn start(upstream_port: u16) -> Self {
        Self::start_with_options(upstream_port, RelayOptions::default()).await
    }

    async fn start_with_options(upstream_port: u16, options: RelayOptions) -> Self {
        let listener = bind_reusable_local_listener(0).expect("bind counting relay");
        let port = listener.local_addr().expect("relay addr").port();
        let accepted = Arc::new(AtomicU64::new(0));
        let forwarded = Arc::new(AtomicU64::new(0));
        let active_children = Arc::new(AtomicU64::new(0));
        let stop = CancellationToken::new();
        let task_accepted = Arc::clone(&accepted);
        let task_forwarded = Arc::clone(&forwarded);
        let task_active = Arc::clone(&active_children);
        let task_stop = stop.clone();
        let task = tokio::spawn(async move {
            struct ChildGuard(Arc<AtomicU64>);
            impl Drop for ChildGuard {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::SeqCst);
                }
            }
            let mut relays = tokio::task::JoinSet::new();
            let mut failure: Option<String> = None;
            let mut cancelled = false;
            loop {
                tokio::select! {
                    biased;
                    joined = relays.join_next(), if !relays.is_empty() => {
                        match joined {
                            Some(Ok(Ok(()))) => {}
                            Some(Ok(Err(error))) => {
                                failure = Some(error);
                                break;
                            }
                            Some(Err(error)) if error.is_panic() => {
                                failure = Some("relay child panicked".to_owned());
                                break;
                            }
                            Some(Err(error)) => {
                                failure = Some(format!("relay child join failed: {error}"));
                                break;
                            }
                            None => {}
                        }
                    }
                    accepted = listener.accept() => {
                        let Ok((inbound, _)) = accepted else {
                            failure = Some("relay listener accept failed".to_owned());
                            break;
                        };
                        task_accepted.fetch_add(1, Ordering::SeqCst);
                        let target = ("127.0.0.1", upstream_port);
                        let forwarded = Arc::clone(&task_forwarded);
                        let active = Arc::clone(&task_active);
                        let panic_child = options.panic_child;
                        let fail_child = options.fail_child;
                        active.fetch_add(1, Ordering::SeqCst);
                        relays.spawn(async move {
                            let _guard = ChildGuard(active);
                            if panic_child {
                                panic!("scripted relay child panic");
                            }
                            if fail_child {
                                return Err("scripted relay child failure".to_owned());
                            }
                            let Ok(mut outbound) = tokio::net::TcpStream::connect(target).await
                            else {
                                return Ok(());
                            };
                            forwarded.fetch_add(1, Ordering::SeqCst);
                            let mut inbound = inbound;
                            // Per-connection copy completion, reset or timeout ends
                            // only that child; the listener remains available.
                            let _ = tokio::time::timeout(
                                Duration::from_secs(5),
                                tokio::io::copy_bidirectional(&mut inbound, &mut outbound),
                            )
                            .await;
                            Ok(())
                        });
                    }
                    () = task_stop.cancelled() => {
                        cancelled = true;
                        break;
                    }
                }
            }
            if cancelled && let Some(delay) = options.cancel_delay {
                tokio::time::sleep(delay).await;
            }
            relays.abort_all();
            let cleanup_deadline = tokio::time::Instant::now() + Duration::from_secs(2);
            while !relays.is_empty() {
                match tokio::time::timeout_at(cleanup_deadline, relays.join_next()).await {
                    Ok(Some(Ok(Ok(())))) => {}
                    Ok(Some(Ok(Err(error)))) => {
                        if failure.is_none() {
                            failure = Some(error);
                        }
                    }
                    Ok(Some(Err(error))) if error.is_panic() => {
                        if failure.is_none() {
                            failure = Some("relay child panicked during cleanup".to_owned());
                        }
                    }
                    Ok(Some(Err(_))) => {}
                    Ok(None) => break,
                    Err(_) => {
                        if failure.is_none() {
                            failure = Some("relay child cleanup timed out".to_owned());
                        }
                        break;
                    }
                }
            }
            match failure {
                Some(error) => Err(error),
                None => Ok(()),
            }
        });
        Self {
            port,
            accepted,
            forwarded,
            active_children,
            stop,
            task,
        }
    }

    fn port(&self) -> u16 {
        self.port
    }

    fn accepted(&self) -> u64 {
        self.accepted.load(Ordering::SeqCst)
    }

    fn forwarded(&self) -> u64 {
        self.forwarded.load(Ordering::SeqCst)
    }

    fn active_children(&self) -> u64 {
        self.active_children.load(Ordering::SeqCst)
    }

    async fn stop(self) -> Result<(), String> {
        self.stop_with_timeout(Duration::from_secs(5)).await
    }

    async fn stop_with_timeout(mut self, limit: Duration) -> Result<(), String> {
        self.stop.cancel();
        match tokio::time::timeout(limit, &mut self.task).await {
            Ok(Ok(Ok(()))) => Ok(()),
            Ok(Ok(Err(error))) => Err(error),
            Ok(Err(error)) => Err(format!("relay task join failed: {error}")),
            Err(_) => {
                self.task.abort();
                match tokio::time::timeout(FIXTURE_REAP_BOUND, &mut self.task).await {
                    Ok(Ok(Ok(()))) | Ok(Err(_)) => {
                        Err("relay stop timed out and the retained task was aborted and reaped"
                            .to_owned())
                    }
                    Ok(Ok(Err(error))) => Err(format!(
                        "relay stop timed out; aborted task failed during reap: {error}"
                    )),
                    Err(_) => Err("relay stop timed out and the retained task did not finish reaping after abort".to_owned()),
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct ListenerOptions {
    panic_on_accept: bool,
    cancel_delay: Option<Duration>,
}

struct RefusingTcpListener {
    port: u16,
    accepted: Arc<AtomicU64>,
    stop: CancellationToken,
    task: tokio::task::JoinHandle<Result<(), String>>,
}

impl RefusingTcpListener {
    async fn start(port: u16) -> Self {
        Self::start_with_options(port, ListenerOptions::default()).await
    }

    async fn start_with_options(port: u16, options: ListenerOptions) -> Self {
        let listener =
            bind_reusable_local_listener(port).expect("bind refusing lifecycle listener");
        let port = listener
            .local_addr()
            .expect("refusing listener addr")
            .port();
        let accepted = Arc::new(AtomicU64::new(0));
        let stop = CancellationToken::new();
        let task_accepted = Arc::clone(&accepted);
        let task_stop = stop.clone();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    () = task_stop.cancelled() => break,
                    accepted = listener.accept() => {
                        match accepted {
                            Ok((stream, _)) => {
                                task_accepted.fetch_add(1, Ordering::SeqCst);
                                if options.panic_on_accept {
                                    panic!("scripted listener accept panic");
                                }
                                drop(stream);
                            }
                            Err(error) => {
                                return Err(format!("listener accept failed: {error}"));
                            }
                        }
                    }
                }
            }
            if let Some(delay) = options.cancel_delay {
                tokio::time::sleep(delay).await;
            }
            Ok(())
        });
        Self {
            port,
            accepted,
            stop,
            task,
        }
    }

    fn port(&self) -> u16 {
        self.port
    }

    fn accepted(&self) -> u64 {
        self.accepted.load(Ordering::SeqCst)
    }

    async fn stop(self) -> Result<(), String> {
        self.stop_with_timeout(Duration::from_secs(5)).await
    }

    async fn stop_with_timeout(mut self, limit: Duration) -> Result<(), String> {
        self.stop.cancel();
        match tokio::time::timeout(limit, &mut self.task).await {
            Ok(Ok(Ok(()))) => Ok(()),
            Ok(Ok(Err(error))) => Err(error),
            Ok(Err(error)) => Err(format!("listener task join failed: {error}")),
            Err(_) => {
                self.task.abort();
                match tokio::time::timeout(FIXTURE_REAP_BOUND, &mut self.task).await {
                    Ok(Ok(Ok(()))) | Ok(Err(_)) => Err(
                        "listener stop timed out and the retained task was aborted and reaped"
                            .to_owned(),
                    ),
                    Ok(Ok(Err(error))) => Err(format!(
                        "listener stop timed out; aborted task failed during reap: {error}"
                    )),
                    Err(_) => Err("listener stop timed out and the retained task did not finish reaping after abort".to_owned()),
                }
            }
        }
    }
}

struct HoldReadStore<S> {
    inner: S,
    key: String,
    ordinal: usize,
    seen: AtomicUsize,
    arrived: StdMutex<Option<tokio::sync::oneshot::Sender<()>>>,
    release: tokio::sync::Notify,
}

impl<S> HoldReadStore<S> {
    fn new(inner: S, key: String, ordinal: usize) -> (Self, tokio::sync::oneshot::Receiver<()>) {
        let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
        (
            Self {
                inner,
                key,
                ordinal,
                seen: AtomicUsize::new(0),
                arrived: StdMutex::new(Some(arrived_tx)),
                release: tokio::sync::Notify::new(),
            },
            arrived_rx,
        )
    }

    fn release(&self) {
        self.release.notify_one();
    }

    fn matching_read(&self, key: &quervant_objectstore::ObjectKey) -> Option<usize> {
        if key.as_str() == self.key {
            Some(self.seen.fetch_add(1, Ordering::SeqCst) + 1)
        } else {
            None
        }
    }
}

impl<S: quervant_objectstore::ObjectStore> quervant_objectstore::ObjectStore for HoldReadStore<S> {
    fn capabilities(&self) -> quervant_objectstore::ObjectStoreCapabilities {
        self.inner.capabilities()
    }

    async fn put(
        &self,
        key: &quervant_objectstore::ObjectKey,
        expected: &quervant_objectstore::ContentDescriptor,
        body: &[u8],
        precondition: quervant_objectstore::PutPrecondition,
        limits: &quervant_objectstore::TransferLimits,
    ) -> Result<quervant_objectstore::PutOutcome, quervant_objectstore::ObjectStoreError> {
        self.inner
            .put(key, expected, body, precondition, limits)
            .await
    }

    async fn get(
        &self,
        key: &quervant_objectstore::ObjectKey,
        range: Option<quervant_objectstore::ByteRange>,
        limits: &quervant_objectstore::TransferLimits,
    ) -> Result<Vec<u8>, quervant_objectstore::ObjectStoreError> {
        self.inner.get(key, range, limits).await
    }

    async fn head(
        &self,
        key: &quervant_objectstore::ObjectKey,
    ) -> Result<quervant_objectstore::ObjectMetadata, quervant_objectstore::ObjectStoreError> {
        self.inner.head(key).await
    }

    async fn delete(
        &self,
        key: &quervant_objectstore::ObjectKey,
    ) -> Result<(), quervant_objectstore::ObjectStoreError> {
        self.inner.delete(key).await
    }
}

impl<S: quervant_objectstore::ConditionalObjectStore> quervant_objectstore::ConditionalObjectStore
    for HoldReadStore<S>
{
    async fn read_versioned(
        &self,
        key: &quervant_objectstore::ObjectKey,
        limits: &quervant_objectstore::TransferLimits,
    ) -> Result<quervant_objectstore::VersionedObject, quervant_objectstore::ObjectStoreError> {
        let ordinal = self.matching_read(key);
        let result = self.inner.read_versioned(key, limits).await;
        if ordinal == Some(self.ordinal) {
            if let Some(sender) = self.arrived.lock().expect("hold arrival lock").take() {
                let _ = sender.send(());
            }
            self.release.notified().await;
        }
        result
    }

    async fn create_if_absent(
        &self,
        key: &quervant_objectstore::ObjectKey,
        content: &quervant_objectstore::ContentDescriptor,
        body: &[u8],
        limits: &quervant_objectstore::TransferLimits,
    ) -> Result<(), quervant_objectstore::ConditionalWriteError> {
        self.inner
            .create_if_absent(key, content, body, limits)
            .await
    }

    async fn compare_and_swap(
        &self,
        key: &quervant_objectstore::ObjectKey,
        expected_version: &quervant_objectstore::ObjectVersion,
        content: &quervant_objectstore::ContentDescriptor,
        body: &[u8],
        limits: &quervant_objectstore::TransferLimits,
    ) -> Result<(), quervant_objectstore::ConditionalWriteError> {
        self.inner
            .compare_and_swap(key, expected_version, content, body, limits)
            .await
    }
}

fn use_san_authority_leaf_node(config: &Path, leaf: &pki::Leaf) {
    let mut value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(config).expect("read config")).expect("config json");
    value["authority_pinned_leaf"] = serde_json::json!(hex(&leaf.fingerprint));
    write_private(config, &serde_json::to_vec(&value).unwrap());
}

fn use_san_authority_leaf_coordinator(config: &Path, leaf: &pki::Leaf) {
    let mut value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(config).expect("read config")).expect("config json");
    let ca = value["authority_server"]["ca_file"].clone();
    value["authority_server"] = serde_json::json!({
        "cert_file": leaf.cert.display().to_string(),
        "key_file": leaf.key.display().to_string(),
        "ca_file": ca,
    });
    write_private(config, &serde_json::to_vec(&value).unwrap());
}

fn widen_integration_memory(config: &Path) {
    let mut value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(config).expect("read config")).expect("config json");
    if let Some(entries) = value
        .get_mut("capacity_roster")
        .and_then(serde_json::Value::as_array_mut)
    {
        for entry in entries {
            if let Some(share) = entry
                .get_mut("share")
                .and_then(serde_json::Value::as_object_mut)
            {
                share.insert("memory_mib".to_owned(), serde_json::json!(8192));
            }
        }
    }
    write_private(config, &serde_json::to_vec(&value).unwrap());
}

async fn setup_single_node_rig(
    label: &str,
    second: bool,
    full_case: &str,
) -> (
    ParentRig,
    Coordinator,
    PathBuf,
    PathBuf,
    PathBuf,
    PathBuf,
    u16,
    u16,
) {
    let (mut rig, coord, _) = prepare_rig(label, second).await;
    let workspace = rig.fresh_workspace(&format!("{label}-node"));
    let config_dir = rig.fresh_dir(&format!("{label}-config"));
    let verification = rig.fresh_dir(&format!("{label}-verify"));
    let node_port = free_port();
    let authority_port = free_port();
    let node_config = write_node_config(
        &rig,
        &config_dir,
        "node",
        Incarnation::new(1).unwrap(),
        &workspace,
        node_port,
        authority_port,
    );
    let server_leaf = rig.cluster().pki.members[0].clone();
    use_san_authority_leaf_node(&node_config, &server_leaf);
    widen_integration_memory(&node_config);
    let _ = full_case;
    (
        rig,
        coord,
        workspace,
        config_dir,
        verification,
        node_config,
        node_port,
        authority_port,
    )
}

async fn install_owner_both(
    rig: &ParentRig,
    coord: &mut Coordinator,
    label: &str,
) -> Vec<WriterGrant> {
    let mut grants = Vec::new();
    for ordinal in 0..2u32 {
        let shard = shard_id(ordinal);
        let grant = allocate_writer_grant_ready(rig, coord, shard, label).await;
        coord
            .install_owner(shard, grant.grant_id(), &rig.fixture.authority_store(0))
            .await
            .expect("install integration owner");
        grants.push(grant);
    }
    grants
}

async fn install_owner_shard0(
    rig: &ParentRig,
    coord: &mut Coordinator,
    label: &str,
) -> WriterGrant {
    let grant = allocate_writer_grant_ready(rig, coord, shard_id(0), label).await;
    coord
        .install_owner(
            shard_id(0),
            grant.grant_id(),
            &rig.fixture.authority_store(0),
        )
        .await
        .expect("install integration shard0 owner");
    grant
}

async fn wait_empty_handles(
    rig: &ParentRig,
    transport: &Arc<LifecycleTransport>,
    assignments: &[(Assignment, Assignment)],
) {
    for (writer, reader) in assignments {
        wait_reader_report_shard(
            rig,
            reader.shard(),
            false,
            reader.node_id(),
            reader.incarnation(),
            None,
            |o| o == ObservedReader::ReportedEmpty,
            "integration empty reader report",
        )
        .await;
        wait_probe_reader(
            rig,
            transport,
            *reader,
            |probe| matches!(probe, SlotProbeResult::Empty(_)),
            "integration empty reader probe",
        )
        .await;
        wait_probe_writer(
            rig,
            transport,
            *writer,
            |probe| {
                matches!(
                    probe,
                    crate::control::lifecycle::LifecycleResult::WriterEmpty(_)
                )
            },
            "integration empty writer probe",
            None,
        )
        .await;
    }
}

async fn wait_tcp_listener(port: u16) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "listener on port {port} did not become reachable"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn ensure_coordinator_leader(coord: &mut Coordinator) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(45);
    loop {
        match coord.tick().await {
            Ok(
                CoordinatorTick::Acquired { .. }
                | CoordinatorTick::Stable { .. }
                | CoordinatorTick::Changed { .. },
            ) => return,
            Ok(_)
            | Err(
                ControlError::Conflict
                | ControlError::Unavailable
                | ControlError::Deadline
                | ControlError::AmbiguousWrite
                | ControlError::LeaseLost
                | ControlError::NotLeader,
            ) => {}
            Err(error) => panic!("unexpected coordinator leader failure: {error:?}"),
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "coordinator leader timeout"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn stop_coordinator(child: HostChild) {
    let status = child.stop_graceful().await;
    assert!(status.success(), "coordinator child shutdown failed");
}

async fn stop_node(child: SelfChild) {
    let status = child.stop_graceful().await;
    assert!(status.success(), "node child shutdown failed");
}

fn coordinator_config_for(
    rig: &ParentRig,
    config_dir: &Path,
    workspace: &Path,
    verification: &Path,
    node_port: u16,
    authority_port: u16,
    instructions: serde_json::Value,
) -> PathBuf {
    let config = write_coordinator_config(
        rig,
        config_dir,
        "coordinator",
        workspace,
        node_port,
        authority_port,
        verification,
        instructions,
    );
    let server_leaf = rig.cluster().pki.members[0].clone();
    use_san_authority_leaf_coordinator(&config, &server_leaf);
    widen_integration_memory(&config);
    config
}

fn spawn_coordinator(config: &Path) -> HostChild {
    let binary = host_binary("quervant-coordinator", "QUERVANT_HOST_COORDINATOR_BIN");
    HostChild::spawn(&binary, config)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn integration_i_real_r01_enrollment_empty_committed_active() {
    if integration_child_requested() {
        run_integration_i_child_host().await;
        return;
    }
    let (
        mut rig,
        mut coord,
        workspace,
        config_dir,
        verification,
        node_config,
        node_port,
        authority_port,
    ) = setup_single_node_rig("i01", true, R01_FULL_CASE).await;
    let pki = rig.cluster().pki.clone();
    let inc1 = Incarnation::new(1).unwrap();
    let mut node_host = spawn_integration_node(R01_FULL_CASE, &node_config, &[]);
    wait_node_live(&rig, inc1).await;

    // Before trusted enrolment the node can register and serve mTLS, but no
    // authenticated lifecycle probe can produce an eligible capability and no
    // grant, publication or Active catalog transition occurs.
    let provisional_reader = Assignment::new(
        shard_id(0),
        AssignmentRole::Reader,
        node(),
        inc1,
        AssignmentRevision::new(1).unwrap(),
    )
    .unwrap();
    let provisional_writer = Assignment::new(
        shard_id(0),
        AssignmentRole::WriterIntent,
        node(),
        inc1,
        AssignmentRevision::new(1).unwrap(),
    )
    .unwrap();
    let catalog_index_key = catalog_index_key(index_id());
    let raw_before = rig.raw(b"/quervant/v1/").await;
    assert_eq!(
        crate::catalog::codec::IndexRecord::decode(
            &raw_before
                .get(&catalog_index_key)
                .expect("catalog index")
                .value
        )
        .unwrap()
        .lifecycle,
        crate::catalog::IndexLifecycle::Provisioned
    );
    let grants_before = rig.raw(b"/quervant/v1/publication/grants/").await;
    assert!(
        !grants_before.is_empty(),
        "provisioning initialized empty grant domains"
    );
    for record in grants_before.values() {
        let allocation = crate::catalog::codec::GrantAllocation::decode(&record.value)
            .expect("canonical grant allocation");
        assert!(
            allocation.is_empty(),
            "no writer grant may be allocated before enrolment"
        );
    }
    let (qpub_before, etag_before, pointer_before) = read_qpub_at(&rig, 0);
    assert!(pointer_before.owner().is_none() && pointer_before.committed().is_none());
    let objects_before = rig.fixture.list_keys();
    let probe_transport = integration_transport(
        &rig,
        &pki.coord_a,
        pki.nodes[0].fingerprint,
        node(),
        inc1,
        node_port,
    );
    let unenrolled_reader = probe_transport
        .reader_slot_probe()
        .probe(&SlotProbeRequest::new(rig.cluster().native(), provisional_reader, None).unwrap())
        .await;
    assert!(
        matches!(unenrolled_reader, SlotProbeResult::Unavailable),
        "unenrolled probe must not be positive: {unenrolled_reader:?}"
    );
    let cancel = CancellationToken::new();
    let writer_request = crate::control::lifecycle::LifecycleRequest::new(
        rig.cluster().native(),
        provisional_writer,
        None,
    )
    .unwrap();
    let unenrolled_writer = probe_transport
        .observe_writer(&writer_request, Duration::from_secs(5), &cancel)
        .await
        .unwrap_or(crate::control::lifecycle::LifecycleResult::Unavailable);
    assert!(
        matches!(
            unenrolled_writer,
            crate::control::lifecycle::LifecycleResult::Unavailable
        ),
        "unenrolled writer probe must not be positive: {unenrolled_writer:?}"
    );
    let raw_after_denial = rig.raw(b"/quervant/v1/").await;
    assert_eq!(
        raw_after_denial
            .get(&catalog_index_key)
            .map(|record| &record.value),
        raw_before
            .get(&catalog_index_key)
            .map(|record| &record.value)
    );
    assert_eq!(
        rig.raw(b"/quervant/v1/publication/grants/").await,
        grants_before
    );
    assert_eq!(read_qpub_at(&rig, 0).0, qpub_before);
    assert_eq!(read_qpub_at(&rig, 0).1, etag_before);
    assert_eq!(rig.fixture.list_keys(), objects_before);

    // Exact enrolment, assignments, grant installation and real handles.
    enrol_live_node(&rig, &mut coord, inc1).await;
    let assignments = wait_assignments_for_node(&rig, &mut coord, node(), inc1).await;
    let _grants = install_owner_both(&rig, &mut coord, "i01").await;
    wait_empty_handles(&rig, &probe_transport, &assignments).await;
    let stat = integration_stat(&mut node_host, 1).await;
    assert!(
        stat.reader_records >= 2 && stat.writer_records >= 2,
        "local owner handles exist"
    );

    // A local coordinator host supplies the authenticated Authority service.
    coord
        .resign()
        .await
        .expect("resign before coordinator host");
    let coord_config = coordinator_config_for(
        &rig,
        &config_dir,
        &workspace,
        &verification,
        node_port,
        authority_port,
        serde_json::json!([]),
    );
    let coord_child = spawn_coordinator(&coord_config);
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    wait_tcp_listener(authority_port).await;

    // Commit one real document through the owned writer handle.
    let (writer0, reader0) = assignments[0];
    let confirmed =
        integration_confirmed_mutate(&mut node_host, 2, writer0, "r01-doc", "omega").await;
    assert_eq!(
        confirmed.get(3).map(String::as_str),
        Some("OK"),
        "{confirmed:?}"
    );
    assert_eq!(confirmed.get(4).map(String::as_str), Some("CONFIRMED"));
    assert_eq!(confirmed.get(5).map(String::as_str), Some("1"));
    let ready = wait_reader_report_shard(
        &rig,
        shard_id(0),
        false,
        node(),
        inc1,
        Some(reader0.assignment_revision().get()),
        |o| matches!(o, ObservedReader::ReportedReady { generation: 1, .. }),
        "r01 committed report",
    )
    .await;
    assert!(matches!(
        ready,
        ObservedReader::ReportedReady { generation: 1, .. }
    ));
    let pointer = read_qpub_at(&rig, 0).2;
    let committed = pointer.committed().expect("committed generation one");
    let ready_probe = wait_probe_reader(
        &rig,
        &probe_transport,
        reader0,
        |probe| {
            matches!(
                probe,
                SlotProbeResult::Ready(binding)
                    if binding.assignment == reader0
                        && binding.target == SlotTarget::Committed(committed)
            )
        },
        "r01 committed reader probe",
    )
    .await;
    assert!(matches!(ready_probe, SlotProbeResult::Ready(_)));
    let fresh = open_fresh_reader_shard(&rig, 0, &pointer).await;
    assert_eq!(
        search_keys(fresh.reader.snapshot().as_ref(), "omega"),
        vec!["r01-doc"]
    );
    drop(fresh.reader);
    fresh.workspace.close().unwrap();

    // The raw etcd grant/recovery records stay exact while catalog is still
    // Provisioned until the trusted instruction.
    let raw_committed = rig.raw(b"/quervant/v1/").await;
    let grant_record = raw_committed
        .get(&grant_key(shard_id(0)))
        .expect("raw grant record");
    let recovery_record = raw_committed
        .get(&recovery_key(shard_id(0)))
        .expect("raw recovery record");
    assert!(!grant_record.value.is_empty());
    assert_eq!(
        crate::catalog::codec::IndexRecord::decode(
            &raw_committed.get(&catalog_index_key).unwrap().value
        )
        .unwrap()
        .lifecycle,
        crate::catalog::IndexLifecycle::Provisioned
    );

    // Trusted activation instruction through a real Coordinator host.
    stop_coordinator(coord_child).await;
    let activation_config = coordinator_config_for(
        &rig,
        &config_dir,
        &workspace,
        &verification,
        node_port,
        authority_port,
        serde_json::json!([{
            "kind": "activate_index",
            "index_id": 1,
            "provisioning_operation": provisioning(0x91).to_string(),
            "activation_operation": op(0x61).to_string(),
        }]),
    );
    let before_catalog = rig.raw(b"/quervant/v1/catalog/").await;
    let qpub_before_activation = capture_activation_qpub(&rig);
    let active_coord = spawn_coordinator(&activation_config);
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    wait_tcp_listener(authority_port).await;
    let after_all = wait_index_active_raw(&mut rig, activation_operation()).await;
    let after_catalog: BTreeMap<_, _> = after_all
        .into_iter()
        .filter(|(key, _)| key.starts_with(b"/quervant/v1/catalog/"))
        .collect();
    assert_catalog_transition(&before_catalog, &after_catalog, activation_operation());
    assert_activation_qpub_unchanged(&rig, &qpub_before_activation);

    // Stable replay: fresh authority observations continue while raw authority
    // bytes, report sequence, physical opens and materializations stay fixed.
    let _ = observed_cycles(&mut node_host).await;
    let stat_before = integration_stat(&mut node_host, 3).await;
    let qpub_before_replay = read_qpub_at(&rig, 0);
    let publication_before = rig.raw(b"/quervant/v1/publication/").await;
    let catalog_before_replay = rig.raw(b"/quervant/v1/catalog/").await;
    let enrollment_before = rig.raw(b"/quervant/v1/enrollment/").await;
    let raw_live_before = rig.raw(b"/quervant/v1/").await;
    let live_before = decode_live_record(&rig, &raw_live_before, node());
    let reader_digest = proxied_workspace_digest(&workspace.join("reader"));
    let writer_digest = proxied_workspace_digest(&workspace.join("writer"));
    let cycles = observed_cycles(&mut node_host).await;
    let _ = wait_cycle_after(&mut node_host, cycles + 2).await;
    let stat_after = integration_stat(&mut node_host, 4).await;
    assert_eq!(stat_after.reader_core_opens, stat_before.reader_core_opens);
    assert_eq!(stat_after.writer_core_opens, stat_before.writer_core_opens);
    assert_eq!(stat_after.tasks_started, stat_before.tasks_started);
    assert_eq!(
        stat_after.peak_materialization_slots,
        stat_before.peak_materialization_slots
    );
    assert!(
        stat_after.reader_evidence > stat_before.reader_evidence
            || stat_after.reader_qpub_reads > stat_before.reader_qpub_reads,
        "stable reconcile keeps fresh authority checks"
    );
    assert_eq!(stat_after.pins, 0);
    assert_eq!(stat_after.queued, 0);
    assert_eq!(stat_after.unsettled, 0);
    assert_eq!(read_qpub_at(&rig, 0).0, qpub_before_replay.0);
    assert_eq!(read_qpub_at(&rig, 0).1, qpub_before_replay.1);
    assert_eq!(
        rig.raw(b"/quervant/v1/publication/").await,
        publication_before
    );
    assert_eq!(
        rig.raw(b"/quervant/v1/catalog/").await,
        catalog_before_replay
    );
    assert_eq!(
        rig.raw(b"/quervant/v1/enrollment/").await,
        enrollment_before
    );
    let raw_live_after = rig.raw(b"/quervant/v1/").await;
    let live_after = decode_live_record(&rig, &raw_live_after, node());
    assert_eq!(live_after.report_seq, live_before.report_seq);
    assert_eq!(live_after.reports, live_before.reports);
    assert_eq!(
        proxied_workspace_digest(&workspace.join("reader")),
        reader_digest
    );
    assert_eq!(
        proxied_workspace_digest(&workspace.join("writer")),
        writer_digest
    );

    // Valid control already succeeded. Targeted identity negatives change one
    // dimension at a time without mutating authority or producing readiness.
    let stat_before_negatives = integration_stat(&mut node_host, 5).await;
    let objects_before_negatives = rig.fixture.list_keys();
    let catalog_before_negatives = rig.raw(b"/quervant/v1/catalog/").await;
    let raw_channel = integration_pinned_lifecycle_channel(
        &rig,
        &pki.coord_a,
        pki.nodes[0].fingerprint,
        node_port,
    )
    .await
    .expect("valid pinned raw lifecycle channel");
    let mut raw_client =
        crate::rpc::lifecycle_wire::search_node_lifecycle_client::SearchNodeLifecycleClient::new(
            raw_channel,
        )
        .max_decoding_message_size(crate::service::MAX_MESSAGE_BYTES)
        .max_encoding_message_size(crate::service::MAX_MESSAGE_BYTES);
    let valid_request =
        crate::control::lifecycle::LifecycleRequest::new(rig.cluster().native(), reader0, None)
            .unwrap();
    let valid_before = integration_raw_lifecycle_call(&mut raw_client, &valid_request, 0x31)
        .await
        .expect("valid raw lifecycle reply");
    let header_id = crate::service::RequestId::new(&integration_header(0x31).request_id).unwrap();
    assert!(matches!(
        crate::rpc::lifecycle_codec::result_from_reply(
            &valid_before,
            header_id,
            &valid_request,
            crate::service::CAP_OBSERVE_SLOT_V1,
        )
        .expect("valid raw reply binding"),
        crate::control::lifecycle::LifecycleResult::ReaderCommitted(_)
    ));
    let stat_valid_before = integration_stat(&mut node_host, 6).await;
    assert_eq!(
        stat_valid_before.lifecycle_observed,
        stat_before_negatives.lifecycle_observed + 1
    );

    let obsolete_assignment = Assignment::new(
        reader0.shard(),
        AssignmentRole::Reader,
        node(),
        Incarnation::new(2).unwrap(),
        reader0.assignment_revision(),
    )
    .unwrap();
    assert_ne!(obsolete_assignment, reader0);
    assert_eq!(obsolete_assignment.shard(), reader0.shard());
    assert_eq!(obsolete_assignment.role(), reader0.role());
    assert_eq!(obsolete_assignment.node_id(), reader0.node_id());
    assert_eq!(
        obsolete_assignment.assignment_revision(),
        reader0.assignment_revision()
    );
    assert_ne!(obsolete_assignment.incarnation(), reader0.incarnation());
    let obsolete_request = crate::control::lifecycle::LifecycleRequest::new(
        rig.cluster().native(),
        obsolete_assignment,
        None,
    )
    .unwrap();
    let obsolete_status = integration_raw_lifecycle_call(&mut raw_client, &obsolete_request, 0x32)
        .await
        .expect_err("obsolete incarnation must be forbidden");
    assert!(
        integration_raw_forbidden_reply(&obsolete_status, &integration_header(0x32).request_id),
        "{obsolete_status:?}"
    );
    let stat_after_obsolete = integration_stat(&mut node_host, 7).await;
    assert_eq!(
        stat_after_obsolete.lifecycle_observed, stat_valid_before.lifecycle_observed,
        "forbidden request performs no owner observation"
    );
    assert_eq!(
        stat_after_obsolete.lifecycle_pre_dispatch,
        stat_valid_before.lifecycle_pre_dispatch + 1
    );
    let valid_after = integration_raw_lifecycle_call(&mut raw_client, &valid_request, 0x33)
        .await
        .expect("valid raw reply after refusal");
    let header_id_after =
        crate::service::RequestId::new(&integration_header(0x33).request_id).unwrap();
    assert!(matches!(
        crate::rpc::lifecycle_codec::result_from_reply(
            &valid_after,
            header_id_after,
            &valid_request,
            crate::service::CAP_OBSERVE_SLOT_V1,
        )
        .expect("valid raw reply binding after refusal"),
        crate::control::lifecycle::LifecycleResult::ReaderCommitted(_)
    ));
    let stat_raw_done = integration_stat(&mut node_host, 8).await;
    assert_eq!(
        stat_raw_done.lifecycle_observed,
        stat_valid_before.lifecycle_observed + 1
    );

    // Wrong server pin: direct pinned TLS dial to the real listener through an
    // owned counting relay. The dial reaches the node listener, fails
    // certificate verification and dispatches no RPC.
    let relay = CountingForwardRelay::start(node_port).await;
    let correct_tls = integration_pinned_lifecycle_channel(
        &rig,
        &pki.coord_a,
        pki.nodes[0].fingerprint,
        relay.port(),
    )
    .await
    .expect("correct pin direct TLS control");
    drop(correct_tls);
    let stat_tls_control = integration_stat(&mut node_host, 9).await;
    assert_eq!(
        stat_tls_control.lifecycle_observed,
        stat_raw_done.lifecycle_observed
    );
    assert_eq!(
        stat_tls_control.lifecycle_pre_dispatch,
        stat_raw_done.lifecycle_pre_dispatch
    );
    let accepted_before_wrong = relay.accepted();
    let forwarded_before_wrong = relay.forwarded();
    let wrong_pin_result = integration_pinned_lifecycle_channel(
        &rig,
        &pki.coord_a,
        pki.nodes[1].fingerprint,
        relay.port(),
    )
    .await;
    assert!(
        wrong_pin_result.is_err(),
        "wrong pinned leaf must fail TLS verification before RPC dispatch"
    );
    let tls_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while relay.accepted() <= accepted_before_wrong || relay.forwarded() <= forwarded_before_wrong {
        assert!(
            tokio::time::Instant::now() < tls_deadline,
            "wrong-pin dial did not reach the node listener"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    drop(wrong_pin_result);
    relay.stop().await.expect("stop counting relay");
    let stat_after_wrong_pin = integration_stat(&mut node_host, 10).await;
    assert_eq!(
        stat_after_wrong_pin.lifecycle_observed, stat_raw_done.lifecycle_observed,
        "wrong pin reaches no owner observation"
    );
    assert_eq!(
        stat_after_wrong_pin.lifecycle_pre_dispatch, stat_raw_done.lifecycle_pre_dispatch,
        "wrong pin dispatches no request"
    );
    let valid_transport_after = integration_transport(
        &rig,
        &pki.coord_a,
        pki.nodes[0].fingerprint,
        node(),
        inc1,
        node_port,
    );
    let valid_after_negatives = valid_transport_after
        .reader_slot_probe()
        .probe(&SlotProbeRequest::new(rig.cluster().native(), reader0, None).unwrap())
        .await;
    assert!(
        matches!(valid_after_negatives, SlotProbeResult::Ready(_)),
        "valid probe after negatives: {valid_after_negatives:?}"
    );
    assert_eq!(
        rig.raw(b"/quervant/v1/publication/").await,
        publication_before
    );
    assert_eq!(read_qpub_at(&rig, 0).0, qpub_before_replay.0);
    assert_eq!(read_qpub_at(&rig, 0).1, qpub_before_replay.1);
    assert_eq!(rig.fixture.list_keys(), objects_before_negatives);
    assert_eq!(
        rig.raw(b"/quervant/v1/catalog/").await,
        catalog_before_negatives
    );
    assert_eq!(
        grant_record.value,
        publication_before[&grant_key(shard_id(0))].value
    );
    assert_eq!(
        recovery_record.value,
        publication_before[&recovery_key(shard_id(0))].value
    );

    stop_coordinator(active_coord).await;
    stop_node(node_host).await;
    rig.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn integration_i_real_r02_pinned_reader_replacement_and_capacity() {
    if integration_child_requested() {
        run_integration_i_child_host().await;
        return;
    }
    let (mut rig, mut coord) = prepare_two_node_both_rig("i02").await;
    let pki = rig.cluster().pki.clone();
    let inc1 = Incarnation::new(1).unwrap();
    let workspace1 = rig.fresh_workspace("i02-node1");
    let workspace2 = rig.fresh_workspace("i02-node2");
    let config_dir = rig.fresh_dir("i02-config");
    let verification = rig.fresh_dir("i02-verify");
    let node1_port = free_port();
    let node2_port = free_port();
    let authority_port = free_port();
    let node1_config = write_two_node_config(
        &rig,
        &config_dir,
        "node1",
        1,
        0,
        &workspace1,
        &workspace2,
        &workspace1,
        node1_port,
        authority_port,
        None,
    );
    let node2_config = write_two_node_config(
        &rig,
        &config_dir,
        "node2",
        2,
        1,
        &workspace1,
        &workspace2,
        &workspace2,
        node2_port,
        authority_port,
        None,
    );
    let coord_config = write_two_node_coordinator_config(
        &rig,
        &config_dir,
        &workspace1,
        &workspace2,
        node1_port,
        node2_port,
        authority_port,
        &verification,
        serde_json::json!([]),
    );
    let server_leaf = rig.cluster().pki.members[0].clone();
    use_san_authority_leaf_node(&node1_config, &server_leaf);
    use_san_authority_leaf_node(&node2_config, &server_leaf);
    use_san_authority_leaf_coordinator(&coord_config, &server_leaf);
    let mut node1 = spawn_integration_node(R02_FULL_CASE, &node1_config, &[]);
    let mut node2 = spawn_integration_node(R02_FULL_CASE, &node2_config, &[]);
    wait_node_live_for(&rig, node_id(1), inc1).await;
    wait_node_live_for(&rig, node_id(2), inc1).await;
    enrol_activation_node(&rig, &mut coord, node_id(1), inc1).await;
    enrol_activation_node(&rig, &mut coord, node_id(2), inc1).await;
    let (writer0, reader0) = wait_shard_assignment(&rig, &mut coord, 0, Some(node_id(1))).await;
    let reader0 = reader0.expect("node1 shard0 reader");
    assert_eq!(reader0.node_id(), node_id(1));
    let (writer1, reader1) = wait_shard_assignment(&rig, &mut coord, 1, Some(node_id(2))).await;
    let reader1 = reader1.expect("node2 shard1 reader");
    assert_eq!(reader1.node_id(), node_id(2));
    let grant0 = allocate_writer_grant_ready(&rig, &mut coord, shard_id(0), "i02-0").await;
    coord
        .install_owner(
            shard_id(0),
            grant0.grant_id(),
            &rig.fixture.authority_store(0),
        )
        .await
        .expect("install shard0 owner");
    assert_eq!(writer1.node_id(), node_id(2));
    let grant1 = allocate_writer_grant_ready(&rig, &mut coord, shard_id(1), "i02-1").await;
    coord
        .install_owner(
            shard_id(1),
            grant1.grant_id(),
            &rig.fixture.authority_store(1),
        )
        .await
        .expect("install shard1 owner");
    let transport = activation_transport(
        &rig,
        &[
            (node_id(1), inc1, node1_port, pki.nodes[0].fingerprint),
            (node_id(2), inc1, node2_port, pki.nodes[1].fingerprint),
        ],
    );
    wait_reader_report_shard(
        &rig,
        shard_id(0),
        false,
        node_id(1),
        inc1,
        Some(reader0.assignment_revision().get()),
        |o| o == ObservedReader::ReportedEmpty,
        "r02 node1 shard0 empty",
    )
    .await;
    wait_probe_reader(
        &rig,
        &transport,
        reader0,
        |probe| matches!(probe, SlotProbeResult::Empty(_)),
        "r02 node1 reader empty probe",
    )
    .await;
    wait_probe_writer(
        &rig,
        &transport,
        writer0,
        |probe| {
            matches!(
                probe,
                crate::control::lifecycle::LifecycleResult::WriterEmpty(_)
            )
        },
        "r02 node1 writer empty probe",
        None,
    )
    .await;
    wait_reader_report_shard(
        &rig,
        shard_id(1),
        false,
        node_id(2),
        inc1,
        Some(reader1.assignment_revision().get()),
        |o| o == ObservedReader::ReportedEmpty,
        "r02 node2 shard1 empty",
    )
    .await;

    coord
        .resign()
        .await
        .expect("resign before coordinator host");
    let coord_child = spawn_coordinator(&coord_config);
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    wait_tcp_listener(authority_port).await;

    // G1 commit and a real held ReaderLifecycle::pin on G1.
    let g1 = integration_confirmed_mutate(&mut node1, 10, writer0, "g1-doc", "alpha").await;
    assert_eq!(g1.get(4).map(String::as_str), Some("CONFIRMED"), "{g1:?}");
    assert_eq!(g1.get(5).map(String::as_str), Some("1"));
    wait_reader_report_shard(
        &rig,
        shard_id(0),
        false,
        node_id(1),
        inc1,
        Some(reader0.assignment_revision().get()),
        |o| matches!(o, ObservedReader::ReportedReady { generation: 1, .. }),
        "r02 G1 ready",
    )
    .await;
    let pin1 = integration_pin(&mut node1, 11, "g1", reader0).await;
    assert_eq!(pin1.get(3).map(String::as_str), Some("OK"), "{pin1:?}");
    assert_eq!(pin1.get(4).map(String::as_str), Some("COMMITTED:1"));
    let stat_g1 = integration_stat(&mut node1, 12).await;
    assert_eq!(stat_g1.pins, 1);
    assert_eq!(
        integration_search(&mut node1, 13, "g1", "alpha").await,
        vec!["QVI", "13", "SEARCH", "OK", "1", "g1-doc"]
    );

    // G2 replacement overlaps the retained G1 pin using node1's configured
    // second reader slot.
    let g2 = integration_confirmed_mutate(&mut node1, 14, writer0, "g2-doc", "beta").await;
    assert_eq!(g2.get(4).map(String::as_str), Some("CONFIRMED"), "{g2:?}");
    assert_eq!(g2.get(5).map(String::as_str), Some("2"));
    let pointer2 = read_qpub_at(&rig, 0).2;
    let committed2 = pointer2.committed().expect("G2 committed");
    assert_eq!(committed2.generation().get(), 2);
    wait_reader_report_shard(
        &rig,
        shard_id(0),
        false,
        node_id(1),
        inc1,
        Some(reader0.assignment_revision().get()),
        |o| matches!(o, ObservedReader::ReportedReady { generation: 2, .. }),
        "r02 G2 ready before G1 pin drains",
    )
    .await;
    wait_probe_reader(
        &rig,
        &transport,
        reader0,
        |probe| {
            matches!(
                probe,
                SlotProbeResult::Ready(binding)
                    if binding.target == SlotTarget::Committed(committed2)
            )
        },
        "r02 G2 probe",
    )
    .await;
    let pin2 = integration_pin(&mut node1, 15, "g2", reader0).await;
    assert_eq!(
        pin2.get(4).map(String::as_str),
        Some("COMMITTED:2"),
        "{pin2:?}"
    );
    assert_eq!(
        integration_search(&mut node1, 16, "g1", "alpha")
            .await
            .last()
            .map(String::as_str),
        Some("g1-doc")
    );
    assert_eq!(
        integration_search(&mut node1, 17, "g1", "beta")
            .await
            .get(4)
            .map(String::as_str),
        Some("0")
    );
    assert_eq!(
        integration_search(&mut node1, 18, "g2", "beta")
            .await
            .last()
            .map(String::as_str),
        Some("g2-doc")
    );
    let stat_overlap = integration_stat(&mut node1, 19).await;
    assert_eq!(stat_overlap.pins, 2);
    assert_eq!(stat_overlap.peak_reader_slots, 2);
    assert!(stat_overlap.peak_reader_slots <= 2);
    assert!(stat_overlap.peak_writer_slots <= 2);
    assert!(stat_overlap.peak_materialization_slots <= 2);
    assert!(stat_overlap.peak_memory_mib <= 4096);
    assert!(stat_overlap.peak_workspace_mib <= 8192);
    assert!(stat_overlap.held_reader_slots <= 2);
    assert!(stat_overlap.held_memory_mib <= 4096);
    assert!(stat_overlap.held_workspace_mib <= 8192);

    // G3 is published while both slots are retained by pinned G1 and G2. The
    // third physical open cannot start and no premature Released/ready G3 report
    // is fabricated.
    let g3 = integration_confirmed_mutate(&mut node1, 20, writer0, "g3-doc", "gamma").await;
    assert_eq!(g3.get(4).map(String::as_str), Some("CONFIRMED"), "{g3:?}");
    assert_eq!(g3.get(5).map(String::as_str), Some("3"));
    let pointer3 = read_qpub_at(&rig, 0).2;
    assert_eq!(pointer3.committed().unwrap().generation().get(), 3);
    let cycles = observed_cycles(&mut node1).await;
    let _ = wait_cycle_after(&mut node1, cycles + 3).await;
    let raw_live_saturated = rig.raw(b"/quervant/v1/").await;
    let live_saturated = decode_live_record(&rig, &raw_live_saturated, node_id(1));
    assert!(
        !report_has_ready_for_generation(&live_saturated.reports, 0, 3),
        "capacity-saturated G3 must not report ready"
    );
    assert!(
        !report_has_released(&live_saturated.reports, 0),
        "pinned G1/G2 must not report premature Released"
    );
    let saturated_probe = transport
        .reader_slot_probe()
        .probe(&SlotProbeRequest::new(rig.cluster().native(), reader0, None).unwrap())
        .await;
    let saturated_not_g3 = !matches!(
        &saturated_probe,
        SlotProbeResult::Ready(binding)
            if binding.target == SlotTarget::Committed(pointer3.committed().unwrap())
    );
    assert!(
        saturated_not_g3,
        "saturated G3 must not install: {saturated_probe:?}"
    );
    let stat_saturated = integration_stat(&mut node1, 21).await;
    assert_eq!(stat_saturated.peak_reader_slots, 2);
    assert!(stat_saturated.held_reader_slots <= 2);
    let objects_before_release = rig.fixture.list_keys();

    // Releasing G1 releases its verified workspace; G3 admission then succeeds
    // while G2 remains pinned and readable.
    let unpin1 = integration_unpin(&mut node1, 22, "g1").await;
    assert_eq!(unpin1.get(3).map(String::as_str), Some("OK"), "{unpin1:?}");
    wait_reader_report_shard(
        &rig,
        shard_id(0),
        false,
        node_id(1),
        inc1,
        Some(reader0.assignment_revision().get()),
        |o| matches!(o, ObservedReader::ReportedReady { generation: 3, .. }),
        "r02 G3 ready after G1 release",
    )
    .await;
    wait_probe_reader(
        &rig,
        &transport,
        reader0,
        |probe| {
            matches!(
                probe,
                SlotProbeResult::Ready(binding)
                    if binding.target == SlotTarget::Committed(pointer3.committed().unwrap())
            )
        },
        "r02 G3 probe",
    )
    .await;
    assert_eq!(
        integration_search(&mut node1, 23, "g2", "beta")
            .await
            .last()
            .map(String::as_str),
        Some("g2-doc")
    );
    assert_eq!(
        integration_search(&mut node1, 24, "g2", "gamma")
            .await
            .get(4)
            .map(String::as_str),
        Some("0")
    );
    let pin3 = integration_pin(&mut node1, 25, "g3", reader0).await;
    assert_eq!(
        pin3.get(4).map(String::as_str),
        Some("COMMITTED:3"),
        "{pin3:?}"
    );
    assert_eq!(
        integration_search(&mut node1, 26, "g3", "gamma")
            .await
            .last()
            .map(String::as_str),
        Some("g3-doc")
    );
    assert_eq!(
        rig.fixture.list_keys(),
        objects_before_release,
        "no remote deletion"
    );

    // Positive unpinned replacement control after releasing all pins.
    assert_eq!(integration_unpin(&mut node1, 27, "g2").await[3], "OK");
    assert_eq!(integration_unpin(&mut node1, 28, "g3").await[3], "OK");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
    loop {
        let stat = integration_stat(&mut node1, 29).await;
        if stat.pins == 0 && stat.queued == 0 && stat.unsettled == 0 {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "pins did not drain");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let g4 = integration_confirmed_mutate(&mut node1, 30, writer0, "g4-doc", "delta").await;
    assert_eq!(g4.get(4).map(String::as_str), Some("CONFIRMED"), "{g4:?}");
    assert_eq!(g4.get(5).map(String::as_str), Some("4"));
    wait_reader_report_shard(
        &rig,
        shard_id(0),
        false,
        node_id(1),
        inc1,
        Some(reader0.assignment_revision().get()),
        |o| matches!(o, ObservedReader::ReportedReady { generation: 4, .. }),
        "r02 positive unpinned G4",
    )
    .await;
    let stat1 = integration_stat(&mut node1, 31).await;
    let stat2 = integration_stat(&mut node2, 32).await;
    assert!(!stat1.cleanup_pending);
    assert!(!stat2.cleanup_pending);
    assert!(stat1.peak_reader_slots + stat2.peak_reader_slots <= 4);
    assert!(stat1.peak_writer_slots + stat2.peak_writer_slots <= 4);
    assert!(stat1.peak_materialization_slots + stat2.peak_materialization_slots <= 4);
    assert!(stat1.peak_memory_mib + stat2.peak_memory_mib <= 8192);
    assert!(stat1.peak_workspace_mib + stat2.peak_workspace_mib <= 16384);

    stop_coordinator(coord_child).await;
    stop_node(node1).await;
    stop_node(node2).await;
    rig.finish().await;
}

use crate::control::NodeMode;

async fn integration_receive(child: &mut SelfChild, id: u64) -> Vec<String> {
    let prefix = format!("QVI\t{id}\t");
    let line = child
        .next_prefixed_line(&prefix, Duration::from_secs(90))
        .await;
    line.split('\t').map(str::to_owned).collect()
}

async fn integration_send_mutate(
    child: &mut SelfChild,
    id: u64,
    assignment: Assignment,
    key: &str,
    body: &str,
) {
    child
        .send_line(&format!(
            "{id}\tMUTATE\t{}\t{}\t{}\t{}\t{key}\t{body}",
            assignment.shard().shard(),
            assignment.node_id().get(),
            assignment.incarnation().get(),
            assignment.assignment_revision().get(),
        ))
        .await;
}

fn two_node_capacity_entries(workspace1: &Path, workspace2: &Path) -> serde_json::Value {
    serde_json::json!([
        {
            "node_id": 1,
            "failure_domain": 1,
            "roles": "both",
            "reader_slots": 2,
            "writer_slots": 2,
            "bootstrap_slots": 2,
            "memory_units": 12,
            "disk_units": 16,
            "host_id": 1,
            "workspace_root": workspace1.display().to_string(),
            "share": {
                "readers": 2, "writers": 2, "materializations": 2,
                "queue_items": 32, "memory_mib": 4096, "workspace_mib": 8192,
                "in_flight_calls": 8, "get_rate_mib_s": 128, "get_burst_mib": 64
            }
        },
        {
            "node_id": 2,
            "failure_domain": 2,
            "roles": "both",
            "reader_slots": 2,
            "writer_slots": 2,
            "bootstrap_slots": 2,
            "memory_units": 12,
            "disk_units": 16,
            "host_id": 2,
            "workspace_root": workspace2.display().to_string(),
            "share": {
                "readers": 2, "writers": 2, "materializations": 2,
                "queue_items": 32, "memory_mib": 4096, "workspace_mib": 8192,
                "in_flight_calls": 8, "get_rate_mib_s": 128, "get_burst_mib": 64
            }
        }
    ])
}

fn write_two_node_config(
    rig: &ParentRig,
    config_dir: &Path,
    name: &str,
    id: u64,
    leaf_index: usize,
    workspace1: &Path,
    workspace2: &Path,
    own_workspace: &Path,
    lifecycle_port: u16,
    authority_port: u16,
    authority_endpoint: Option<&str>,
) -> PathBuf {
    let cluster = rig.cluster();
    let pki = &cluster.pki;
    let leaf = &pki.nodes[leaf_index];
    let ports: Vec<u16> = (0..3).map(|index| cluster.client_port_at(index)).collect();
    let endpoints: Vec<serde_json::Value> = ports
        .iter()
        .map(|port| {
            serde_json::json!({
                "endpoint": format!("https://127.0.0.1:{port}"),
                "dns_name": "localhost",
                "ca_file": pki.ca.display().to_string(),
                "cert_file": leaf.cert.display().to_string(),
                "key_file": leaf.key.display().to_string(),
            })
        })
        .collect();
    let authority = authority_endpoint
        .map(str::to_owned)
        .unwrap_or_else(|| format!("https://127.0.0.1:{authority_port}"));
    let value = serde_json::json!({
        "version": 1,
        "kind": "search_node",
        "cluster_id": hex(cid().as_bytes()),
        "native_cluster_id": cluster.native(),
        "node_id": id,
        "incarnation": 1,
        "principal_id": format!("d03-node-{id:016x}"),
        "enrollment_fingerprint": hex(&leaf.fingerprint),
        "workspace_root": own_workspace.display().to_string(),
        "etcd_endpoints": endpoints,
        "capacity_roster": two_node_capacity_entries(workspace1, workspace2),
        "s3_endpoint": rig.fixture.http.endpoint(),
        "s3_region": rig.fixture.http.region(),
        "s3_bucket": rig.fixture.bucket,
        "s3_prefix": "",
        "reader_credentials": {
            "access_key": rig.fixture.reader.access,
            "secret_key": rig.fixture.reader.secret,
        },
        "writer_credentials": {
            "access_key": rig.fixture.writer.access,
            "secret_key": rig.fixture.writer.secret,
        },
        "lifecycle_bind": format!("127.0.0.1:{lifecycle_port}"),
        "lifecycle_server": {
            "cert_file": leaf.cert.display().to_string(),
            "key_file": leaf.key.display().to_string(),
            "ca_file": pki.ca.display().to_string(),
        },
        "peer_bindings": [{
            "principal_id": "coord-a",
            "fingerprint": hex(&pki.coord_a.fingerprint),
            "role": "coordinator",
        }],
        "authority_endpoint": authority,
        "authority_pinned_leaf": hex(&pki.coord_b.fingerprint),
        "authority_dns_name": "localhost",
        "authority_ca_file": pki.ca.display().to_string(),
        "authority_cert_file": leaf.cert.display().to_string(),
        "authority_key_file": leaf.key.display().to_string(),
    });
    write_private(
        &config_dir.join(format!("{name}.json")),
        serde_json::to_vec(&value).unwrap().as_slice(),
    )
}

fn write_two_node_coordinator_config(
    rig: &ParentRig,
    config_dir: &Path,
    workspace1: &Path,
    workspace2: &Path,
    node1_port: u16,
    node2_port: u16,
    authority_port: u16,
    verification: &Path,
    instructions: serde_json::Value,
) -> PathBuf {
    let cluster = rig.cluster();
    let pki = &cluster.pki;
    let ports: Vec<u16> = (0..3).map(|index| cluster.client_port_at(index)).collect();
    let endpoints: Vec<serde_json::Value> = ports
        .iter()
        .map(|port| {
            serde_json::json!({
                "endpoint": format!("https://127.0.0.1:{port}"),
                "dns_name": "localhost",
                "ca_file": pki.ca.display().to_string(),
                "cert_file": pki.coord_a.cert.display().to_string(),
                "key_file": pki.coord_a.key.display().to_string(),
            })
        })
        .collect();
    let value = serde_json::json!({
        "version": 1,
        "kind": "coordinator",
        "cluster_id": hex(cid().as_bytes()),
        "native_cluster_id": cluster.native(),
        "coordinator_id": 1,
        "etcd_endpoints": endpoints,
        "enrollment_roster": [
            {
                "principal_id": "d03-node-0000000000000001",
                "fingerprint": hex(&pki.nodes[0].fingerprint),
                "node_id": 1,
                "incarnation": 1,
                "role": "search_node",
            },
            {
                "principal_id": "d03-node-0000000000000002",
                "fingerprint": hex(&pki.nodes[1].fingerprint),
                "node_id": 2,
                "incarnation": 1,
                "role": "search_node",
            }
        ],
        "capacity_roster": two_node_capacity_entries(workspace1, workspace2),
        "s3_endpoint": rig.fixture.http.endpoint(),
        "s3_region": rig.fixture.http.region(),
        "s3_bucket": rig.fixture.bucket,
        "s3_prefix": "",
        "authority_credentials": {
            "access_key": rig.fixture.authority.access,
            "secret_key": rig.fixture.authority.secret,
        },
        "authority_bind": format!("127.0.0.1:{authority_port}"),
        "authority_server": {
            "cert_file": pki.coord_b.cert.display().to_string(),
            "key_file": pki.coord_b.key.display().to_string(),
            "ca_file": pki.ca.display().to_string(),
        },
        "lifecycle_endpoints": [
            {
                "node_id": 1,
                "incarnation": 1,
                "endpoint": format!("https://127.0.0.1:{node1_port}"),
                "pinned_leaf": hex(&pki.nodes[0].fingerprint),
                "dns_name": "localhost",
                "ca_file": pki.ca.display().to_string(),
                "cert_file": pki.coord_a.cert.display().to_string(),
                "key_file": pki.coord_a.key.display().to_string(),
            },
            {
                "node_id": 2,
                "incarnation": 1,
                "endpoint": format!("https://127.0.0.1:{node2_port}"),
                "pinned_leaf": hex(&pki.nodes[1].fingerprint),
                "dns_name": "localhost",
                "ca_file": pki.ca.display().to_string(),
                "cert_file": pki.coord_a.cert.display().to_string(),
                "key_file": pki.coord_a.key.display().to_string(),
            }
        ],
        "verification_workspace": verification.display().to_string(),
        "authority_scope": {"index_id": 1, "shard": 0, "shard_count": 2},
        "local_instructions": instructions,
    });
    write_private(
        &config_dir.join("coordinator.json"),
        serde_json::to_vec(&value).unwrap().as_slice(),
    )
}

async fn prepare_two_node_both_rig(label: &str) -> (ParentRig, Coordinator) {
    let cluster = ClusterFixture::start().await;
    let expected = {
        let _ = EtcdCatalog::bootstrap_new(cluster.config(&cluster.pki.catalog_bootstrap))
            .await
            .expect("catalog bootstrap");
        let mut catalog = EtcdCatalog::open(cluster.config(&cluster.pki.catalog_writer))
            .await
            .expect("catalog open");
        catalog
            .create(op(1), index_name(), &text_schema(), 2)
            .await
            .expect("create index")
            .entry_version()
    };
    bootstrap_control(cluster.endpoints(&cluster.pki.bootstrap))
        .await
        .expect("control bootstrap");
    let fixture = PublicationFixture::provision(label, cid(), index_id(), 2).await;
    let roster = EnrollmentRoster::new(
        cid(),
        cluster.native(),
        vec![
            EnrollmentEntry::new(
                format!("d03-node-{:016x}", node_id(1).get()),
                cluster.pki.nodes[0].fingerprint,
                node_id(1),
                Incarnation::new(1).unwrap(),
                ServiceRole::SearchNode,
            )
            .unwrap(),
            EnrollmentEntry::new(
                format!("d03-node-{:016x}", node_id(2).get()),
                cluster.pki.nodes[1].fingerprint,
                node_id(2),
                Incarnation::new(1).unwrap(),
                ServiceRole::SearchNode,
            )
            .unwrap(),
        ],
    )
    .unwrap();
    let verifier_dir = temp_dir("i-two-verify");
    let verifier = PublicationVerifier::new(verifier_dir.path());
    let mut enrollment = Coordinator::with_enrollment(
        cluster.endpoints(&cluster.pki.coord_a),
        CoordinatorId::new(8).unwrap(),
        roster.clone(),
    )
    .unwrap();
    acquire(&mut enrollment).await;
    match enrollment.bootstrap_enrollment().await {
        Ok(_) | Err(ControlError::AlreadyInitialized) => {}
        Err(error) => panic!("enrollment bootstrap: {error:?}"),
    }
    enrollment.resign().await.expect("resign enrollment");
    let mut coord = Coordinator::new(
        cluster.endpoints(&cluster.pki.coord_a),
        CoordinatorId::new(1).unwrap(),
    );
    acquire(&mut coord).await;
    for id_value in 1..=2u64 {
        coord
            .configure_node(
                NodeProfile::new(
                    node_id(id_value),
                    FailureDomain::new(id_value as u32).unwrap(),
                    RoleMask::BOTH,
                    NodeCapacity::new(2, 2, 2, 12, 16).unwrap(),
                )
                .unwrap(),
            )
            .await
            .expect("configure two-node profile");
    }
    coord
        .manage_index(index_id(), PlacementPolicy::new(1, 2, 3, 3, 4).unwrap())
        .await
        .expect("manage index");
    assert_eq!(
        coord
            .begin_provisioning(index_id(), expected, activation_provisioning())
            .await
            .expect("begin provisioning"),
        BeginOutcome::Admitted
    );
    for ordinal in 0..2u32 {
        let store = fixture.authority_store(ordinal as usize);
        assert_eq!(
            coord
                .initialize_provisioning_shard(
                    index_id(),
                    activation_provisioning(),
                    ordinal,
                    &store,
                )
                .await
                .expect("initialize shard"),
            ConfirmOutcome::Confirmed
        );
    }
    let finish_store = fixture.authority_store(0);
    assert_eq!(
        coord
            .finish_provisioning(
                index_id(),
                activation_provisioning(),
                op(0x92),
                &finish_store
            )
            .await
            .expect("finish provisioning"),
        FinishOutcome::Provisioned
    );
    for ordinal in 0..2u32 {
        let shard = shard_id(ordinal);
        for id in [node_id(1), node_id(2)] {
            cluster
                .grant_exact_recovery_read(id, &recovery_key(shard))
                .await;
            cluster
                .grant_exact_writer_control_read(id, &grant_key(shard), &recovery_key(shard))
                .await;
        }
    }
    (
        ParentRig {
            cluster: Some(cluster),
            fixture,
            roster,
            verifier,
            temps: vec![verifier_dir],
        },
        coord,
    )
}

async fn wait_shard_assignment(
    rig: &ParentRig,
    coord: &mut Coordinator,
    ordinal: u32,
    expected_writer: Option<NodeId>,
) -> (Assignment, Option<Assignment>) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(40);
    loop {
        let _ = coord.tick().await;
        let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
            .view()
            .await
            .expect("control view");
        if let Some(shard) = view
            .managed()
            .iter()
            .find(|managed| managed.index_id() == index_id())
            .and_then(|managed| {
                managed
                    .shards()
                    .iter()
                    .find(|shard| shard.shard() == shard_id(ordinal))
            })
        {
            let writer = shard.writer();
            let reader = shard
                .readers()
                .iter()
                .map(|entry| *entry.assignment())
                .next();
            if let Some(writer) = writer
                && reader.is_some()
                && expected_writer.is_none_or(|expected| writer.node_id() == expected)
            {
                return (writer, reader);
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "shard {ordinal} assignment timeout expecting writer {expected_writer:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn wait_shard0_assignment(
    rig: &ParentRig,
    coord: &mut Coordinator,
    expected_writer: Option<NodeId>,
) -> (Assignment, Option<Assignment>) {
    wait_shard_assignment(rig, coord, 0, expected_writer).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn integration_i_real_r03_fenced_writer_handoff_and_ambiguity() {
    if integration_child_requested() {
        run_integration_i_child_host().await;
        return;
    }
    run_r03_interleaving("i03late", false).await;
    run_r03_interleaving("i03drop", true).await;
}

async fn wait_writer_usable(child: &mut SelfChild, assignment: Assignment) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let status = integration_status(child, 479, "writer", assignment).await;
        if matches!(
            status.get(4).map(String::as_str),
            Some("READY") | Some("EMPTY")
        ) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "writer did not recover after pre-dispatch refusal: {status:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn integration_confirmed_mutate(
    child: &mut SelfChild,
    id: u64,
    assignment: Assignment,
    key: &str,
    body: &str,
) -> Vec<String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(45);
    loop {
        let frame = integration_mutate(child, id, assignment, key, body).await;
        if frame.get(3).map(String::as_str) == Some("ERR")
            && frame.get(4).map(String::as_str) == Some("E2_TRANSPORT")
        {
            wait_writer_usable(child, assignment).await;
            assert!(
                tokio::time::Instant::now() < deadline,
                "writer mutation did not recover after pre-dispatch refusal"
            );
            continue;
        }
        return frame;
    }
}

async fn drain_r03_writer(rig: &ParentRig, coord: &mut Coordinator, writer: Assignment) {
    let id = writer.node_id();
    let cluster = rig.cluster();
    let mut observer = ControlReader::new(cluster.endpoints(&cluster.pki.observer));
    let before = observer.view().await.expect("observe before drain");
    let leader = before.leader().expect("successor leader before drain");

    // Live reader reports can change a guarded revision between the pinned
    // snapshot and the drain CAS. Conflict guarantees no write was applied.
    // Each new call takes a fresh snapshot under the same leadership session.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    let mut conflicts = 0;
    loop {
        match coord.set_node_mode(id, NodeMode::Draining).await {
            Ok(ChangeOutcome::Changed) => break,
            Ok(ChangeOutcome::Unchanged) => panic!("old writer was already draining"),
            Err(ControlError::Conflict) => {
                conflicts += 1;
                assert!(conflicts < 8, "repeated drain conflicts");
                assert!(tokio::time::Instant::now() < deadline, "drain timeout");
            }
            Err(ControlError::AmbiguousWrite) => panic!("ambiguous drain"),
            Err(ControlError::NotLeader) => panic!("lost leadership before drain"),
            Err(ControlError::LeaseLost) => panic!("lost drain lease"),
            Err(ControlError::Deadline) => panic!("drain operation expired"),
            Err(error) => panic!("drain old writer: {error:?}"),
        }
    }

    // No scheduler tick or new grant until the observer sees exactly one
    // desired-state transition in this term on the original live incarnation.
    let after = observer.view().await.expect("observe after drain");
    assert_eq!(after.leader(), Some(leader));
    assert_eq!(after.state_revision(), before.state_revision() + 1);
    assert_eq!(after.last_writing_term(), after.term());
    let drained = after
        .nodes()
        .iter()
        .find(|node| node.profile().node_id() == id)
        .expect("old writer profile");
    assert_eq!(drained.live_incarnation(), Some(writer.incarnation()));
    assert_eq!(drained.mode(), NodeMode::Draining);
}

async fn run_r03_interleaving(label: &str, drop_ack: bool) {
    let (mut rig, mut coord) = prepare_two_node_both_rig(label).await;
    let pki = rig.cluster().pki.clone();
    let inc1 = Incarnation::new(1).unwrap();
    let workspace1 = rig.fresh_workspace(&format!("{label}-node1"));
    let workspace2 = rig.fresh_workspace(&format!("{label}-node2"));
    let config_dir = rig.fresh_dir(&format!("{label}-config"));
    let verification = rig.fresh_dir(&format!("{label}-verify"));
    let node1_port = free_port();
    let node2_port = free_port();
    let authority_port = free_port();
    let authority_proxy = control_proxy::Proxy::start_with_limit(authority_port, 512)
        .await
        .expect("authority proxy");
    let node1_config = write_two_node_config(
        &rig,
        &config_dir,
        "node1",
        1,
        0,
        &workspace1,
        &workspace2,
        &workspace1,
        node1_port,
        authority_port,
        Some(&format!("https://127.0.0.1:{}", authority_proxy.port())),
    );
    let node2_config = write_two_node_config(
        &rig,
        &config_dir,
        "node2",
        2,
        1,
        &workspace1,
        &workspace2,
        &workspace2,
        node2_port,
        authority_port,
        None,
    );
    let coord_config = write_two_node_coordinator_config(
        &rig,
        &config_dir,
        &workspace1,
        &workspace2,
        node1_port,
        node2_port,
        authority_port,
        &verification,
        serde_json::json!([]),
    );
    let server_leaf = rig.cluster().pki.members[0].clone();
    use_san_authority_leaf_node(&node1_config, &server_leaf);
    use_san_authority_leaf_node(&node2_config, &server_leaf);
    use_san_authority_leaf_coordinator(&coord_config, &server_leaf);
    let mut node1 = spawn_integration_node(R03_FULL_CASE, &node1_config, &[]);
    let mut node2 = spawn_integration_node(R03_FULL_CASE, &node2_config, &[]);
    wait_node_live_for(&rig, node_id(1), inc1).await;
    wait_node_live_for(&rig, node_id(2), inc1).await;
    enrol_activation_node(&rig, &mut coord, node_id(1), inc1).await;
    enrol_activation_node(&rig, &mut coord, node_id(2), inc1).await;
    let (writer_old, reader_old) = wait_shard0_assignment(&rig, &mut coord, Some(node_id(1))).await;
    assert_eq!(writer_old.node_id(), node_id(1));
    let grant_one = allocate_writer_grant_ready(&rig, &mut coord, shard_id(0), label).await;
    coord
        .install_owner(
            shard_id(0),
            grant_one.grant_id(),
            &rig.fixture.authority_store(0),
        )
        .await
        .expect("install old owner");
    let transport = activation_transport(
        &rig,
        &[
            (node_id(1), inc1, node1_port, pki.nodes[0].fingerprint),
            (node_id(2), inc1, node2_port, pki.nodes[1].fingerprint),
        ],
    );
    wait_probe_writer(
        &rig,
        &transport,
        writer_old,
        |probe| {
            matches!(
                probe,
                crate::control::lifecycle::LifecycleResult::WriterEmpty(_)
            )
        },
        "r03 initial writer",
        None,
    )
    .await;
    if let Some(reader) = reader_old {
        wait_probe_reader(
            &rig,
            &transport,
            reader,
            |probe| matches!(probe, SlotProbeResult::Empty(_)),
            "r03 initial reader",
        )
        .await;
    }
    coord.resign().await.expect("resign for coordinator host");
    let coord_child = spawn_coordinator(&coord_config);
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    wait_tcp_listener(authority_port).await;

    // Establish the cached authenticated Authority channel with one ordinary
    // commit, then arm one downstream hold for the next publication response.
    // A coordinator renewal turn can refuse pre-dispatch; the typed refusal
    // leaves no publication effect and is retried after the writer reopens.
    let mut next_id = 41u64;
    let first = loop {
        let id = next_id;
        next_id += 1;
        let frame = integration_mutate(&mut node1, id, writer_old, "old-base", "alpha").await;
        if frame.get(3).map(String::as_str) == Some("ERR")
            && frame.get(4).map(String::as_str) == Some("E2_TRANSPORT")
        {
            wait_writer_usable(&mut node1, writer_old).await;
            continue;
        }
        break frame;
    };
    assert_eq!(
        first.get(4).map(String::as_str),
        Some("CONFIRMED"),
        "{first:?}"
    );
    assert_eq!(first.get(5).map(String::as_str), Some("1"));
    authority_proxy
        .hold_buffered()
        .await
        .expect("arm authority hold");
    let mut attempt_id = next_id;
    next_id += 1;
    integration_send_mutate(&mut node1, attempt_id, writer_old, "old-late", "beta").await;
    let hold_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let (qpub_parked, etag_parked, pointer_parked) = loop {
        let mut early_receive = Box::pin(integration_receive(&mut node1, attempt_id));
        let engaged = tokio::select! {
            biased;
            engaged = authority_proxy.wait_hold_engaged(hold_deadline) => engaged,
            frame = &mut early_receive => {
                drop(early_receive);
                if frame.get(1).and_then(|value| value.parse::<u64>().ok()) == Some(attempt_id)
                    && frame.get(3).map(String::as_str) == Some("ERR")
                    && frame.get(4).map(String::as_str) == Some("E2_TRANSPORT")
                {
                    wait_writer_usable(&mut node1, writer_old).await;
                    attempt_id = next_id;
                    next_id += 1;
                    integration_send_mutate(
                        &mut node1,
                        attempt_id,
                        writer_old,
                        "old-late",
                        "beta",
                    )
                    .await;
                    continue;
                }
                panic!("second publication returned unexpected early frame: {frame:?}");
            }
        };
        drop(early_receive);
        engaged.expect("authority response held after real call");
        let parked = read_qpub_at(&rig, 0);
        if parked
            .2
            .committed()
            .map(|committed| committed.generation().get())
            == Some(2)
        {
            break parked;
        }
        // A renewal refusal or trailing frame from the preceding exchange may
        // have been held first; release it and re-arm until the held bytes
        // follow the real generation-two publication.
        authority_proxy
            .release_hold()
            .await
            .expect("release pre-publication held bytes");
        authority_proxy
            .hold_buffered()
            .await
            .expect("re-arm authority hold");
    };
    assert_eq!(pointer_parked.committed().unwrap().generation().get(), 2);
    let committed_two = pointer_parked.committed().unwrap();
    let fresh_two = open_fresh_reader_shard(&rig, 0, &pointer_parked).await;
    assert_eq!(
        search_keys(fresh_two.reader.snapshot().as_ref(), "alpha"),
        vec!["old-base"]
    );
    assert_eq!(
        search_keys(fresh_two.reader.snapshot().as_ref(), "beta"),
        vec!["old-late"]
    );
    drop(fresh_two.reader);
    fresh_two.workspace.close().unwrap();
    let stat_parked = integration_stat(&mut node1, 51).await;
    assert!(stat_parked.writer_core_opens >= 1);

    if drop_ack {
        authority_proxy
            .drop_hold()
            .await
            .expect("drop held authority response");
        let unknown = integration_receive(&mut node1, attempt_id).await;
        let attempt_text = attempt_id.to_string();
        assert_eq!(
            unknown.get(1).map(String::as_str),
            Some(attempt_text.as_str())
        );
        assert_eq!(unknown.get(2).map(String::as_str), Some("MUTATE"));
        assert_eq!(unknown.get(3).map(String::as_str), Some("OK"));
        assert_eq!(unknown.get(4).map(String::as_str), Some("UNKNOWN"));
        assert_eq!(read_qpub_at(&rig, 0).0, qpub_parked);
        assert_eq!(read_qpub_at(&rig, 0).1, etag_parked);
    }

    // Move the writer assignment and grant to the separately enrolled successor.
    // The Authority host is terminated abruptly because its in-flight call is
    // intentionally held or already dropped; the successor leader is admitted
    // only after the durable leader lease ends.
    rig.cluster_mut()
        .root()
        .try_delete(&crate::control::leader_key())
        .await
        .expect("raw leader key clear for rapid failover");
    acquire(&mut coord).await;
    let killed = coord_child.kill_abrupt().await;
    assert!(
        !killed.success(),
        "parked Authority host kill must not report success"
    );
    drain_r03_writer(&rig, &mut coord, writer_old).await;
    let (writer_new, _) = wait_shard0_assignment(&rig, &mut coord, Some(node_id(2))).await;
    assert_eq!(writer_new.node_id(), node_id(2));
    let grant_two = allocate_writer_grant_ready(&rig, &mut coord, shard_id(0), label).await;
    assert!(grant_two.epoch().get() > grant_one.epoch().get());
    let installed = coord
        .install_owner(
            shard_id(0),
            grant_two.grant_id(),
            &rig.fixture.authority_store(0),
        )
        .await
        .expect("install successor owner");
    let (qpub_takeover, etag_takeover, pointer_takeover) = read_qpub_at(&rig, 0);
    assert_eq!(pointer_takeover.owner(), Some(installed.owner()));
    assert_eq!(pointer_takeover.committed(), Some(committed_two));
    assert_eq!(pointer_takeover.recovery_generation().get(), 1);
    let raw_grant_after = rig.raw(b"/quervant/v1/publication/grants/").await;
    let grant_record = raw_grant_after
        .get(&grant_key(shard_id(0)))
        .expect("raw successor grant");
    assert!(
        raw_grant_after
            .get(&grant_key(shard_id(0)))
            .is_some_and(|record| record.version > 1)
    );
    assert_ne!(qpub_takeover, qpub_parked);
    assert_ne!(etag_takeover, etag_parked);
    assert!(!grant_record.value.is_empty());

    if !drop_ack {
        authority_proxy
            .release_hold()
            .await
            .expect("release parked response");
        let late = integration_receive(&mut node1, attempt_id).await;
        let attempt_text = attempt_id.to_string();
        assert_eq!(
            late.get(1).map(String::as_str),
            Some(attempt_text.as_str()),
            "{late:?}"
        );
        assert_eq!(late.get(2).map(String::as_str), Some("MUTATE"), "{late:?}");
        assert_eq!(
            late.get(3).map(String::as_str),
            Some("ERR"),
            "late old writer completion must be the typed confirmation refusal: {late:?}"
        );
        assert_eq!(
            late.get(4).map(String::as_str),
            Some("CONFIRMATION_REFUSED"),
            "late old writer completion must be the typed confirmation refusal: {late:?}"
        );
        let (qpub_after_late, etag_after_late, pointer_after_late) = read_qpub_at(&rig, 0);
        assert_eq!(qpub_after_late, qpub_takeover);
        assert_eq!(etag_after_late, etag_takeover);
        assert_eq!(pointer_after_late.owner(), Some(installed.owner()));
    }

    // Restart the Authority host before read-only reconciliation and complete
    // the successor publication as the current eligible writer control.
    coord
        .resign()
        .await
        .expect("resign before successor authority");
    let coord_child = spawn_coordinator(&coord_config);
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    wait_tcp_listener(authority_port).await;
    wait_probe_writer(
        &rig,
        &transport,
        writer_new,
        |probe| {
            matches!(
                probe,
                crate::control::lifecycle::LifecycleResult::WriterCommitted(_)
            )
        },
        "r03 successor writer ready",
        None,
    )
    .await;
    let successor =
        integration_confirmed_mutate(&mut node2, 55, writer_new, "new-doc", "gamma").await;
    assert_eq!(
        successor.get(4).map(String::as_str),
        Some("CONFIRMED"),
        "{successor:?}"
    );
    assert_eq!(successor.get(5).map(String::as_str), Some("3"));
    let pointer_three = read_qpub_at(&rig, 0).2;
    assert_eq!(pointer_three.committed().unwrap().generation().get(), 3);
    let fresh_three = open_fresh_reader_shard(&rig, 0, &pointer_three).await;
    assert_eq!(
        search_keys(fresh_three.reader.snapshot().as_ref(), "alpha"),
        vec!["old-base"]
    );
    assert_eq!(
        search_keys(fresh_three.reader.snapshot().as_ref(), "beta"),
        vec!["old-late"]
    );
    assert_eq!(
        search_keys(fresh_three.reader.snapshot().as_ref(), "gamma"),
        vec!["new-doc"]
    );
    drop(fresh_three.reader);
    fresh_three.workspace.close().unwrap();

    let (qpub_before_reconcile, etag_before_reconcile, _) = read_qpub_at(&rig, 0);
    let keys_before_reconcile = rig.fixture.list_keys();
    let publication_before_reconcile = rig.raw(b"/quervant/v1/publication/").await;
    let reconcile_deadline = tokio::time::Instant::now() + Duration::from_secs(45);
    let reconcile = loop {
        let frame = integration_mutate(&mut node1, 52, writer_old, "", "").await;
        if frame.get(3).map(String::as_str) == Some("ERR")
            && frame.get(4).map(String::as_str) == Some("E2_TRANSPORT")
        {
            assert!(
                tokio::time::Instant::now() < reconcile_deadline,
                "historical reconciliation retry deadline"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        }
        break frame;
    };
    assert_eq!(reconcile.get(1).map(String::as_str), Some("52"));
    assert_eq!(reconcile.get(2).map(String::as_str), Some("MUTATE"));
    assert_eq!(reconcile.get(3).map(String::as_str), Some("OK"));
    assert_eq!(
        reconcile.get(4).map(String::as_str),
        Some("RECONCILED_HISTORICAL"),
        "{reconcile:?}"
    );
    assert_eq!(reconcile.get(5).map(String::as_str), Some("2"));
    let stale_status = integration_status(&mut node1, 53, "writer", writer_old).await;
    assert_ne!(stale_status.get(4).map(String::as_str), Some("READY"));
    let stale_mutate = integration_mutate(&mut node1, 54, writer_old, "old-again", "epsilon").await;
    assert_eq!(
        stale_mutate.get(3).map(String::as_str),
        Some("ERR"),
        "{stale_mutate:?}"
    );
    assert_eq!(read_qpub_at(&rig, 0).0, qpub_before_reconcile);
    assert_eq!(read_qpub_at(&rig, 0).1, etag_before_reconcile);
    assert_eq!(rig.fixture.list_keys(), keys_before_reconcile);
    assert_eq!(
        rig.raw(b"/quervant/v1/publication/").await,
        publication_before_reconcile
    );

    // A current eligible writer still confirms after historical reconciliation.
    let successor_two =
        integration_confirmed_mutate(&mut node2, 58, writer_new, "new-doc-2", "delta").await;
    assert_eq!(
        successor_two.get(4).map(String::as_str),
        Some("CONFIRMED"),
        "{successor_two:?}"
    );
    assert_eq!(successor_two.get(5).map(String::as_str), Some("4"));
    let pointer_four = read_qpub_at(&rig, 0).2;
    assert_eq!(pointer_four.committed().unwrap().generation().get(), 4);
    let fresh_four = open_fresh_reader_shard(&rig, 0, &pointer_four).await;
    assert_eq!(
        search_keys(fresh_four.reader.snapshot().as_ref(), "alpha"),
        vec!["old-base"]
    );
    assert_eq!(
        search_keys(fresh_four.reader.snapshot().as_ref(), "beta"),
        vec!["old-late"]
    );
    assert_eq!(
        search_keys(fresh_four.reader.snapshot().as_ref(), "gamma"),
        vec!["new-doc"]
    );
    assert_eq!(
        search_keys(fresh_four.reader.snapshot().as_ref(), "delta"),
        vec!["new-doc-2"]
    );
    drop(fresh_four.reader);
    fresh_four.workspace.close().unwrap();
    let keys = rig.fixture.list_keys();
    let shard_root = rig.fixture.layouts[0].shard_root();
    let intents = keys
        .iter()
        .filter(|key| key.starts_with(&format!("{shard_root}/authority/intents/g-")))
        .count();
    let history = keys
        .iter()
        .filter(|key| key.starts_with(&format!("{shard_root}/authority/history/g-")))
        .count();
    assert_eq!(intents, 4, "exactly one publication intent per generation");
    assert_eq!(
        history, 3,
        "exactly one committed history per superseded generation"
    );
    // Sum of all concurrent two-node fixture peaks remains within the sum of
    // configured shares and the cluster ceiling.
    let stat1 = integration_stat(&mut node1, 56).await;
    let stat2 = integration_stat(&mut node2, 57).await;
    assert!(stat1.peak_reader_slots + stat2.peak_reader_slots <= 4);
    assert!(stat1.peak_writer_slots + stat2.peak_writer_slots <= 4);
    assert!(stat1.peak_materialization_slots + stat2.peak_materialization_slots <= 4);
    assert!(stat1.peak_memory_mib + stat2.peak_memory_mib <= 8192);
    assert!(stat1.peak_workspace_mib + stat2.peak_workspace_mib <= 16384);

    stop_coordinator(coord_child).await;
    stop_node(node1).await;
    stop_node(node2).await;
    authority_proxy.stop().await.expect("stop authority proxy");
    rig.finish().await;
}

fn write_r04_coordinator_config(
    rig: &ParentRig,
    config_dir: &Path,
    name: &str,
    node_workspace: &Path,
    node1_port: u16,
    node2_port: u16,
    authority_port: u16,
    verification: &Path,
    instructions: serde_json::Value,
) -> PathBuf {
    let cluster = rig.cluster();
    let pki = &cluster.pki;
    let ports: Vec<u16> = (0..3).map(|index| cluster.client_port_at(index)).collect();
    let endpoints: Vec<serde_json::Value> = ports
        .iter()
        .map(|port| {
            serde_json::json!({
                "endpoint": format!("https://127.0.0.1:{port}"),
                "dns_name": "localhost",
                "ca_file": pki.ca.display().to_string(),
                "cert_file": pki.coord_a.cert.display().to_string(),
                "key_file": pki.coord_a.key.display().to_string(),
            })
        })
        .collect();
    let lifecycle_leaf = |leaf: &pki::Leaf, incarnation: u64, port: u16| {
        serde_json::json!({
            "node_id": 1,
            "incarnation": incarnation,
            "endpoint": format!("https://127.0.0.1:{port}"),
            "pinned_leaf": hex(&leaf.fingerprint),
            "dns_name": "localhost",
            "ca_file": pki.ca.display().to_string(),
            "cert_file": pki.coord_a.cert.display().to_string(),
            "key_file": pki.coord_a.key.display().to_string(),
        })
    };
    let capacity_entry = serde_json::json!({
        "node_id": 1,
        "failure_domain": 1,
        "roles": "both",
        "reader_slots": 2,
        "writer_slots": 2,
        "bootstrap_slots": 2,
        "memory_units": 12,
        "disk_units": 16,
        "host_id": 1,
        "workspace_root": node_workspace.display().to_string(),
        "share": {
            "readers": 2, "writers": 2, "materializations": 2,
            "queue_items": 32, "memory_mib": 4096, "workspace_mib": 8192,
            "in_flight_calls": 8, "get_rate_mib_s": 128, "get_burst_mib": 64
        }
    });
    let value = serde_json::json!({
        "version": 1,
        "kind": "coordinator",
        "cluster_id": hex(cid().as_bytes()),
        "native_cluster_id": cluster.native(),
        "coordinator_id": 1,
        "etcd_endpoints": endpoints,
        "enrollment_roster": [
            {
                "principal_id": node_principal(1),
                "fingerprint": hex(&pki.nodes[0].fingerprint),
                "node_id": 1,
                "incarnation": 1,
                "role": "search_node",
            },
            {
                "principal_id": node_principal(2),
                "fingerprint": hex(&pki.nodes[1].fingerprint),
                "node_id": 1,
                "incarnation": 2,
                "role": "search_node",
            }
        ],
        "capacity_roster": [capacity_entry],
        "s3_endpoint": rig.fixture.http.endpoint(),
        "s3_region": rig.fixture.http.region(),
        "s3_bucket": rig.fixture.bucket,
        "s3_prefix": "",
        "authority_credentials": {
            "access_key": rig.fixture.authority.access,
            "secret_key": rig.fixture.authority.secret,
        },
        "authority_bind": format!("127.0.0.1:{authority_port}"),
        "authority_server": {
            "cert_file": pki.coord_b.cert.display().to_string(),
            "key_file": pki.coord_b.key.display().to_string(),
            "ca_file": pki.ca.display().to_string(),
        },
        "lifecycle_endpoints": [
            lifecycle_leaf(&pki.nodes[0], 1, node1_port),
            lifecycle_leaf(&pki.nodes[1], 2, node2_port),
        ],
        "verification_workspace": verification.display().to_string(),
        "authority_scope": {"index_id": 1, "shard": 0, "shard_count": 2},
        "local_instructions": instructions,
    });
    let path = config_dir.join(format!("{name}.json"));
    write_private(&path, serde_json::to_vec(&value).unwrap().as_slice());
    let server_leaf = pki.members[0].clone();
    use_san_authority_leaf_coordinator(&path, &server_leaf);
    widen_integration_memory(&path);
    path
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn integration_i_real_r04_failover_node_loss_restart() {
    if integration_coordinator_child_requested() {
        run_integration_i_child_coordinator().await;
        return;
    }
    if integration_child_requested() {
        run_integration_i_child_host().await;
        return;
    }
    let (
        mut rig,
        mut coord,
        workspace,
        config_dir,
        verification,
        node_config,
        node_port,
        authority_port,
    ) = setup_single_node_rig("i04", true, R04_FULL_CASE).await;
    let pki = rig.cluster().pki.clone();
    let inc1 = Incarnation::new(1).unwrap();
    let inc2 = Incarnation::new(2).unwrap();
    let mut node1 = spawn_integration_node(R04_FULL_CASE, &node_config, &[]);
    wait_node_live(&rig, inc1).await;
    enrol_live_node(&rig, &mut coord, inc1).await;
    let assignments = wait_assignments_for_node(&rig, &mut coord, node(), inc1).await;
    let _grants_one = install_owner_both(&rig, &mut coord, "i04-one").await;
    let transport1 = integration_transport(
        &rig,
        &pki.coord_a,
        pki.nodes[0].fingerprint,
        node(),
        inc1,
        node_port,
    );
    wait_empty_handles(&rig, &transport1, &assignments).await;
    coord
        .resign()
        .await
        .expect("resign before coordinator host");
    let coord_config = coordinator_config_for(
        &rig,
        &config_dir,
        &workspace,
        &verification,
        node_port,
        authority_port,
        serde_json::json!([]),
    );
    let coord_child = spawn_coordinator(&coord_config);
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    let (writer0, reader0) = assignments[0];
    let committed = integration_confirmed_mutate(&mut node1, 60, writer0, "r04-doc", "alpha").await;
    assert_eq!(
        committed.get(4).map(String::as_str),
        Some("CONFIRMED"),
        "{committed:?}"
    );
    assert_eq!(committed.get(5).map(String::as_str), Some("1"));
    wait_reader_report_shard(
        &rig,
        shard_id(0),
        false,
        node(),
        inc1,
        Some(reader0.assignment_revision().get()),
        |o| matches!(o, ObservedReader::ReportedReady { generation: 1, .. }),
        "r04 committed reader",
    )
    .await;
    wait_reader_report_shard(
        &rig,
        shard_id(1),
        false,
        node(),
        inc1,
        Some(assignments[1].1.assignment_revision().get()),
        |o| o == ObservedReader::ReportedEmpty,
        "r04 empty second reader",
    )
    .await;
    let (qpub_one, etag_one, pointer_one) = read_qpub_at(&rig, 0);
    let committed_one = pointer_one.committed().expect("committed generation one");
    let objects_one = rig.fixture.list_keys();

    // Stop the Coordinator child after a committed generation and kill the
    // node abruptly without leave while its leased report remains visible.
    stop_coordinator(coord_child).await;
    let status = node1.kill_abrupt().await;
    assert!(
        !status.success(),
        "abrupt node kill must terminate non-successfully"
    );
    let stale_records = rig.raw(b"/quervant/v1/").await;
    let stale_live_key = live_key_for(node());
    let stale_record = stale_records
        .get(&stale_live_key)
        .expect("stale live record")
        .clone();
    let stale_live = decode_live_record(&rig, &stale_records, node());
    assert_eq!(stale_live.incarnation, inc1);
    assert!(!stale_live.reports.is_empty());
    let before_leader = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
        .view()
        .await
        .unwrap();
    let placement_signature = |view: &crate::control::ControlView| {
        view.managed()
            .iter()
            .flat_map(|managed| managed.shards())
            .map(|shard| {
                (
                    shard.shard(),
                    shard.writer(),
                    shard
                        .readers()
                        .iter()
                        .map(|reader| (*reader.assignment(), reader.desired_mode()))
                        .collect::<Vec<_>>(),
                )
            })
            .collect::<Vec<_>>()
    };
    let catalog_before_refusal = rig.raw(b"/quervant/v1/catalog/").await;
    let publication_before_refusal = rig.raw(b"/quervant/v1/publication/").await;
    let objects_before_refusal = rig.fixture.list_keys();

    // A fresh Coordinator runs the activation instruction while the stale
    // report is still present; the configured lifecycle endpoint is an owned
    // refusing listener that counts every fresh connection attempt.
    let refusing = RefusingTcpListener::start(node_port).await;
    let activation_config = write_r04_coordinator_config(
        &rig,
        &config_dir,
        "coord-activation-early",
        &workspace,
        node_port,
        free_port(),
        authority_port,
        &verification,
        serde_json::json!([{
            "kind": "activate_index",
            "index_id": 1,
            "provisioning_operation": activation_provisioning().to_string(),
            "activation_operation": activation_operation().to_string(),
        }]),
    );
    let mut refusing_coord = spawn_integration_coordinator(R04_FULL_CASE, &activation_config);
    let expected_activation = activation_operation().to_string();
    let attempt_deadline = tokio::time::Instant::now() + Duration::from_secs(45);
    let mut accepted_at_previous_result = refusing.accepted();
    let mut started: HashMap<u64, (String, u64)> = HashMap::new();
    let matched_attempt = loop {
        assert!(
            tokio::time::Instant::now() < attempt_deadline,
            "fresh Coordinator did not complete a refused activation probe attempt"
        );
        let line = refusing_coord
            .next_prefixed_line("QVINS\t", Duration::from_secs(30))
            .await;
        let fields: Vec<&str> = line.split('\t').collect();
        assert_eq!(fields.first().copied(), Some("QVINS"), "{fields:?}");
        match fields.get(1).copied() {
            Some("START") => {
                let attempt: u64 = fields[2].parse().expect("instruction attempt");
                let operation = fields[3].to_owned();
                started.insert(attempt, (operation, refusing.accepted()));
            }
            Some("RESULT") => {
                let attempt: u64 = fields[2].parse().expect("instruction attempt");
                let operation = fields[3];
                let outcome = fields[4];
                let detail = fields[5];
                let advanced = match fields[6] {
                    "0" => false,
                    "1" => true,
                    other => panic!("invalid instruction advanced token {other:?}"),
                };
                let accepted = refusing.accepted();
                let observed_start = started.get(&attempt).cloned();
                if operation == expected_activation
                    && observed_start.is_some()
                    && accepted > accepted_at_previous_result
                {
                    assert_eq!(
                        outcome, "WAIT_FOR_EVIDENCE",
                        "refused activation must complete as typed non-success: {fields:?}"
                    );
                    assert_eq!(
                        detail, "STALE_ASSIGNMENT",
                        "refused activation must be a probe-related non-success: {fields:?}"
                    );
                    assert!(
                        !advanced,
                        "refused activation must not advance the instruction: {fields:?}"
                    );
                    break attempt;
                }
                if operation == expected_activation {
                    assert_ne!(
                        outcome, "COMPLETED",
                        "stale leased report authorized activation: {fields:?}"
                    );
                    if observed_start.is_some() && accepted > accepted_at_previous_result {
                        panic!(
                            "unexpected refused activation outcome: started={observed_start:?} fields={fields:?}"
                        );
                    }
                }
                accepted_at_previous_result = accepted;
            }
            other => panic!("unexpected instruction frame tag {other:?}"),
        }
    };
    assert!(
        matched_attempt > 0,
        "matched activation attempt identity is nonzero"
    );
    let raw_during_refusal = rig.raw(b"/quervant/v1/").await;
    let observed_stale = raw_during_refusal
        .get(&stale_live_key)
        .expect("stale live record still present during fresh probe attempt");
    assert_eq!(observed_stale.value, stale_record.value);
    let observed_live = decode_live_record(&rig, &raw_during_refusal, node());
    assert_eq!(observed_live.report_seq, stale_live.report_seq);
    assert_eq!(observed_live.reports, stale_live.reports);
    let catalog_during_refusal: BTreeMap<_, _> = raw_during_refusal
        .iter()
        .filter(|(key, _)| key.starts_with(b"/quervant/v1/catalog/"))
        .map(|(key, record)| (key.clone(), record.clone()))
        .collect();
    assert_eq!(catalog_during_refusal, catalog_before_refusal);
    assert!(
        !catalog_during_refusal
            .contains_key(&crate::catalog::store::op_key(activation_operation()))
    );
    assert_eq!(
        crate::catalog::codec::IndexRecord::decode(
            &catalog_during_refusal[&catalog_index_key(index_id())].value
        )
        .unwrap()
        .lifecycle,
        crate::catalog::IndexLifecycle::Provisioned
    );
    let publication_during_refusal: BTreeMap<_, _> = raw_during_refusal
        .iter()
        .filter(|(key, _)| key.starts_with(b"/quervant/v1/publication/"))
        .map(|(key, record)| (key.clone(), record.clone()))
        .collect();
    assert_eq!(publication_during_refusal, publication_before_refusal);
    let after_leader = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
        .view()
        .await
        .unwrap();
    assert_eq!(
        after_leader.state_revision(),
        before_leader.state_revision(),
        "fresh leader must not mutate placement from a stale cached report"
    );
    assert_eq!(
        placement_signature(&after_leader),
        placement_signature(&before_leader)
    );
    assert!(after_leader.leader().is_some());
    assert_eq!(read_qpub_at(&rig, 0).0, qpub_one);
    assert_eq!(read_qpub_at(&rig, 0).1, etag_one);
    assert_eq!(rig.fixture.list_keys(), objects_before_refusal);
    assert_eq!(rig.fixture.list_keys(), objects_one);

    let refusing_status = refusing_coord.stop_graceful().await;
    assert!(
        refusing_status.success(),
        "refusing coordinator child shutdown failed"
    );
    refusing.stop().await.expect("stop refusing listener");

    // The old incarnation lease expires; its obsolete listener/incarnation is
    // rejected and its workspace residue is left isolated for the successor.
    let old_workspace_digest = proxied_workspace_digest(&workspace);
    let expiry = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let records = rig.raw(b"/quervant/v1/").await;
        if !records.contains_key(&stale_live_key) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < expiry,
            "abruptly killed node lease did not expire"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let obsolete_probe = transport1
        .reader_slot_probe()
        .probe(&SlotProbeRequest::new(rig.cluster().native(), reader0, None).unwrap())
        .await;
    assert!(
        matches!(obsolete_probe, SlotProbeResult::Unavailable),
        "obsolete incarnation listener must be unavailable: {obsolete_probe:?}"
    );
    acquire(&mut coord).await;

    let workspace2 = rig.fresh_workspace("i04-node2");
    let node2_port = free_port();
    let node2_config = write_node_config(
        &rig,
        &config_dir,
        "node-inc2",
        inc2,
        &workspace2,
        node2_port,
        authority_port,
    );
    let server_leaf = rig.cluster().pki.members[0].clone();
    use_san_authority_leaf_node(&node2_config, &server_leaf);
    widen_integration_memory(&node2_config);
    for shard in [shard_id(0), shard_id(1)] {
        rig.cluster()
            .grant_exact_recovery_read(node_id(2), &recovery_key(shard))
            .await;
        rig.cluster()
            .grant_exact_writer_control_read(node_id(2), &grant_key(shard), &recovery_key(shard))
            .await;
    }
    let mut node2 = spawn_integration_node(R04_FULL_CASE, &node2_config, &[]);
    wait_node_live(&rig, inc2).await;
    enrol_live_node(&rig, &mut coord, inc2).await;
    let assignments2 = wait_assignments_for_node(&rig, &mut coord, node(), inc2).await;
    let mut installed_owners = Vec::new();
    for ordinal in 0..2u32 {
        let grant =
            allocate_writer_grant_ready(&rig, &mut coord, shard_id(ordinal), "i04-two").await;
        let installed = coord
            .install_owner(
                shard_id(ordinal),
                grant.grant_id(),
                &rig.fixture.authority_store(0),
            )
            .await
            .expect("install failover owner");
        installed_owners.push(installed);
    }
    let transport2 = integration_transport(
        &rig,
        &pki.coord_a,
        pki.nodes[1].fingerprint,
        node(),
        inc2,
        node2_port,
    );
    let (writer2, reader2) = assignments2[0];
    wait_reader_report_shard(
        &rig,
        shard_id(0),
        false,
        node(),
        inc2,
        Some(reader2.assignment_revision().get()),
        |o| matches!(o, ObservedReader::ReportedReady { generation: 1, .. }),
        "r04 restarted reader ready",
    )
    .await;
    wait_reader_report_shard(
        &rig,
        shard_id(1),
        false,
        node(),
        inc2,
        Some(assignments2[1].1.assignment_revision().get()),
        |o| o == ObservedReader::ReportedEmpty,
        "r04 restarted empty reader ready",
    )
    .await;
    wait_probe_reader(
        &rig,
        &transport2,
        reader2,
        |probe| {
            matches!(
                probe,
                SlotProbeResult::Ready(binding)
                    if binding.target == SlotTarget::Committed(committed_one)
            )
        },
        "r04 restarted reader probe",
    )
    .await;
    wait_probe_writer(
        &rig,
        &transport2,
        writer2,
        |probe| {
            matches!(
                probe,
                crate::control::lifecycle::LifecycleResult::WriterCommitted(binding)
                    if binding.target == SlotTarget::Committed(committed_one)
            )
        },
        "r04 restarted writer probe",
        None,
    )
    .await;
    wait_shard_handles(
        &rig,
        &transport2,
        assignments2[1].0,
        assignments2[1].1,
        SlotTarget::Empty,
    )
    .await;
    let pointer_after = read_qpub_at(&rig, 0).2;
    assert_eq!(pointer_after.owner(), Some(installed_owners[0].owner()));
    assert_eq!(pointer_after.committed(), Some(committed_one));
    assert_eq!(pointer_after.recovery_generation().get(), 1);
    let recovery = crate::catalog::codec::RecoveryControl::decode(
        &rig.raw(b"/quervant/v1/").await[&recovery_key(shard_id(0))].value,
    )
    .expect("recovery control decode");
    assert_eq!(recovery.phase, crate::catalog::codec::PHASE_NORMAL);
    assert_eq!(recovery.effective_generation, 1);
    assert_eq!(rig.fixture.list_keys(), objects_one, "no remote deletion");
    assert_eq!(
        proxied_workspace_digest(&workspace),
        old_workspace_digest,
        "old workspace is isolated/quarantined without mutation"
    );
    let fresh = open_fresh_reader_shard(&rig, 0, &pointer_one).await;
    assert_eq!(
        search_keys(fresh.reader.snapshot().as_ref(), "alpha"),
        vec!["r04-doc"]
    );
    drop(fresh.reader);
    fresh.workspace.close().unwrap();
    let pin = integration_pin(&mut node2, 61, "r04", reader2).await;
    assert_eq!(
        pin.get(4).map(String::as_str),
        Some("COMMITTED:1"),
        "{pin:?}"
    );
    assert_eq!(
        integration_search(&mut node2, 62, "r04", "alpha")
            .await
            .last()
            .map(String::as_str),
        Some("r04-doc")
    );
    let stat2 = integration_stat(&mut node2, 63).await;
    assert!(
        stat2.reader_core_opens >= 1,
        "successor cold cache materialized"
    );
    assert!(!stat2.cleanup_pending);

    // A final fresh Coordinator uses the real successor listener and exact
    // probes to complete the permitted activation transaction.
    coord
        .resign()
        .await
        .expect("resign for activation coordinator");
    let activation_config = write_r04_coordinator_config(
        &rig,
        &config_dir,
        "coord-activation-final",
        &workspace2,
        node_port,
        node2_port,
        authority_port,
        &verification,
        serde_json::json!([{
            "kind": "activate_index",
            "index_id": 1,
            "provisioning_operation": activation_provisioning().to_string(),
            "activation_operation": activation_operation().to_string(),
        }]),
    );
    let before_catalog = rig.raw(b"/quervant/v1/catalog/").await;
    let qpub_before_activation = capture_activation_qpub(&rig);
    let active_coord = spawn_coordinator(&activation_config);
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    let after_all = wait_index_active_raw(&mut rig, activation_operation()).await;
    let after_catalog: BTreeMap<_, _> = after_all
        .into_iter()
        .filter(|(key, _)| key.starts_with(b"/quervant/v1/catalog/"))
        .collect();
    assert_catalog_transition(&before_catalog, &after_catalog, activation_operation());
    assert_activation_qpub_unchanged(&rig, &qpub_before_activation);
    assert_eq!(
        integration_search(&mut node2, 65, "r04", "alpha")
            .await
            .last()
            .map(String::as_str),
        Some("r04-doc")
    );
    assert_eq!(integration_unpin(&mut node2, 64, "r04").await[3], "OK");
    stop_coordinator(active_coord).await;
    stop_node(node2).await;
    rig.finish().await;
}

async fn current_shard_reader(
    rig: &ParentRig,
    ordinal: u32,
    node_id_value: NodeId,
    incarnation_value: Incarnation,
) -> Assignment {
    let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
        .view()
        .await
        .expect("control view");
    view.managed()
        .iter()
        .find(|managed| managed.index_id() == index_id())
        .and_then(|managed| {
            managed
                .shards()
                .iter()
                .find(|shard| shard.shard() == shard_id(ordinal))
                .and_then(|shard| {
                    shard
                        .readers()
                        .iter()
                        .map(|entry| *entry.assignment())
                        .find(|assignment| {
                            assignment.node_id() == node_id_value
                                && assignment.incarnation() == incarnation_value
                        })
                })
        })
        .expect("current shard reader assignment")
}

async fn raw_set_reader_row(
    rig: &mut ParentRig,
    ordinal: u32,
    new_revision: Option<u64>,
    mode: Option<ReaderMode>,
) -> (u64, u64) {
    let state_key = b"/quervant/v1/control/state";
    let pair = rig
        .cluster_mut()
        .root()
        .try_exact(state_key)
        .await
        .expect("raw state read")
        .expect("control state exists");
    let mut state =
        crate::control::decode_state(&pair.value, cid().as_bytes(), rig.cluster().native())
            .expect("decode control state");
    let state_rev = state.state_rev + 1;
    state.state_rev = state_rev;
    let shard = &mut state.managed[0].shards[ordinal as usize];
    let row = shard
        .readers
        .iter_mut()
        .find(|reader| reader.node_id == node() && reader.incarnation.get() == 1)
        .expect("node reader row");
    let old_rev = row.assignment_rev.get();
    if let Some(revision) = new_revision {
        row.assignment_rev = AssignmentRevision::new(revision).expect("reader revision");
    }
    if let Some(mode) = mode {
        row.mode = mode;
    }
    let new_rev = row.assignment_rev.get();
    let encoded = crate::control::encode_state(cid().as_bytes(), rig.cluster().native(), &state);
    rig.cluster_mut()
        .root()
        .try_put(state_key, &encoded)
        .await
        .expect("raw state write");
    (old_rev, new_rev)
}

async fn current_shard_writer(
    rig: &ParentRig,
    ordinal: u32,
    node_id_value: NodeId,
    incarnation_value: Incarnation,
) -> Assignment {
    let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
        .view()
        .await
        .expect("control view");
    view.managed()
        .iter()
        .find(|managed| managed.index_id() == index_id())
        .and_then(|managed| {
            managed
                .shards()
                .iter()
                .find(|shard| shard.shard() == shard_id(ordinal))
                .and_then(|shard| shard.writer())
        })
        .filter(|assignment| {
            assignment.node_id() == node_id_value && assignment.incarnation() == incarnation_value
        })
        .expect("current shard writer assignment")
}

async fn raw_set_writer_row(rig: &mut ParentRig, ordinal: u32, new_revision: u64) -> (u64, u64) {
    let state_key = b"/quervant/v1/control/state";
    let pair = rig
        .cluster_mut()
        .root()
        .try_exact(state_key)
        .await
        .expect("raw state read")
        .expect("control state exists");
    let mut state =
        crate::control::decode_state(&pair.value, cid().as_bytes(), rig.cluster().native())
            .expect("decode control state");
    state.state_rev += 1;
    let shard = &mut state.managed[0].shards[ordinal as usize];
    let writer = shard.writer.as_mut().expect("node writer row");
    let old_rev = writer.assignment_rev.get();
    writer.assignment_rev = AssignmentRevision::new(new_revision).expect("writer revision");
    let new_rev = writer.assignment_rev.get();
    let encoded = crate::control::encode_state(cid().as_bytes(), rig.cluster().native(), &state);
    rig.cluster_mut()
        .root()
        .try_put(state_key, &encoded)
        .await
        .expect("raw state write");
    (old_rev, new_rev)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn integration_i_real_r05_stale_reports_assignment_and_recovery() {
    if integration_child_requested() {
        run_integration_i_child_host().await;
        return;
    }
    let (mut rig, mut coord) = prepare_two_node_both_rig("i05").await;
    let pki = rig.cluster().pki.clone();
    let inc1 = Incarnation::new(1).unwrap();
    let workspace1 = rig.fresh_workspace("i05-node1");
    let workspace2 = rig.fresh_workspace("i05-node2");
    let config_dir = rig.fresh_dir("i05-config");
    let verification = rig.fresh_dir("i05-verify");
    let node1_port = free_port();
    let node2_port = free_port();
    let authority_port = free_port();
    let (upstream_host, upstream_port) = endpoint_host_port(rig.fixture.http.endpoint());
    let proxy = objectstore_proxy::Proxy::start(&upstream_host, upstream_port).await;
    let node1_config = write_two_node_config(
        &rig,
        &config_dir,
        "node1",
        1,
        0,
        &workspace1,
        &workspace2,
        &workspace1,
        node1_port,
        authority_port,
        None,
    );
    let node2_config = write_two_node_config(
        &rig,
        &config_dir,
        "node2",
        2,
        1,
        &workspace1,
        &workspace2,
        &workspace2,
        node2_port,
        authority_port,
        None,
    );
    let server_leaf = rig.cluster().pki.members[0].clone();
    use_san_authority_leaf_node(&node1_config, &server_leaf);
    use_san_authority_leaf_node(&node2_config, &server_leaf);
    rewrite_s3_endpoint(&node1_config, &proxy.endpoint);
    let mut node_host = spawn_integration_node(R05_FULL_CASE, &node1_config, &[]);
    let node2_host = spawn_integration_node(R05_FULL_CASE, &node2_config, &[]);
    wait_node_live_for(&rig, node_id(1), inc1).await;
    wait_node_live_for(&rig, node_id(2), inc1).await;
    enrol_activation_node(&rig, &mut coord, node_id(1), inc1).await;
    enrol_activation_node(&rig, &mut coord, node_id(2), inc1).await;
    let (writer0, reader0) = wait_shard_assignment(&rig, &mut coord, 0, Some(node_id(1))).await;
    let reader0 = reader0.expect("node1 shard0 reader");
    assert_eq!(reader0.node_id(), node_id(1));
    let _ = wait_shard_assignment(&rig, &mut coord, 1, Some(node_id(2))).await;
    let grant_one = allocate_writer_grant_ready(&rig, &mut coord, shard_id(0), "i05").await;
    coord
        .install_owner(
            shard_id(0),
            grant_one.grant_id(),
            &rig.fixture.authority_store(0),
        )
        .await
        .expect("install i05 owner");
    let transport = activation_transport(
        &rig,
        &[
            (node_id(1), inc1, node1_port, pki.nodes[0].fingerprint),
            (node_id(2), inc1, node2_port, pki.nodes[1].fingerprint),
        ],
    );
    wait_reader_report_shard(
        &rig,
        shard_id(0),
        false,
        node_id(1),
        inc1,
        Some(reader0.assignment_revision().get()),
        |o| o == ObservedReader::ReportedEmpty,
        "r05 initial empty",
    )
    .await;
    wait_probe_reader(
        &rig,
        &transport,
        reader0,
        |probe| matches!(probe, SlotProbeResult::Empty(_)),
        "r05 initial reader empty",
    )
    .await;
    wait_probe_writer(
        &rig,
        &transport,
        writer0,
        |probe| {
            matches!(
                probe,
                crate::control::lifecycle::LifecycleResult::WriterEmpty(_)
            )
        },
        "r05 initial writer empty",
        None,
    )
    .await;

    let _pointer_one = publish_document_shard(
        &rig, &mut coord, 0, grant_one, inc1, "r05-g1", "alpha", 0xa1,
    )
    .await;
    wait_reader_report_shard(
        &rig,
        shard_id(0),
        false,
        node_id(1),
        inc1,
        Some(reader0.assignment_revision().get()),
        |o| matches!(o, ObservedReader::ReportedReady { generation: 1, .. }),
        "r05 G1 ready",
    )
    .await;
    let pin = integration_pin(&mut node_host, 70, "prev", reader0).await;
    assert_eq!(
        pin.get(4).map(String::as_str),
        Some("COMMITTED:1"),
        "{pin:?}"
    );

    // Park the old assignment-revision bootstrap at a real provider GET, then
    // race the desired assignment revision to a new identity.
    let release = Arc::new(tokio::sync::Notify::new());
    proxy.add_rule_with_header(
        objectstore_proxy::Rule {
            method: "GET".to_owned(),
            key_contains: "data/index".to_owned(),
            nth: 1,
            fault: objectstore_proxy::Fault::ForwardThenHold {
                checkpoint: "r05-old-assignment-held".to_owned(),
                release: Arc::clone(&release),
            },
        },
        "authorization",
        &rig.fixture.reader.access,
    );
    let pointer_two =
        publish_document_shard(&rig, &mut coord, 0, grant_one, inc1, "r05-g2", "beta", 0xa2).await;
    let committed_two = pointer_two.committed().expect("G2 committed");
    let park_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while !proxy.checkpoint_hit("r05-old-assignment-held") {
        assert!(
            tokio::time::Instant::now() < park_deadline,
            "old reader bootstrap did not reach provider GET"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let qpub_g2 = capture_activation_qpub(&rig);
    let publication_before_race = rig.raw(b"/quervant/v1/publication/").await;
    let objects_after_g2 = rig.fixture.list_keys();
    let old_rev = reader0.assignment_revision().get();
    let held_operations = integration_ops(&mut node_host, 670, "reader", reader0).await;
    let held_unsettled: Vec<&IntegrationOperation> = held_operations
        .iter()
        .filter(|operation| !operation.settled && operation.phase == "OPENING")
        .collect();
    assert_eq!(
        held_unsettled.len(),
        1,
        "old assignment must own one unsettled opening operation while GET is held: {held_operations:?}"
    );
    let old_operation = held_unsettled[0].generation;
    assert_eq!(
        held_unsettled[0].outcome, "NONE",
        "held operation is not terminal: {held_operations:?}"
    );
    assert_eq!(
        integration_command(&mut node_host, 671, "PAUSE_RECONCILE\t1").await[3],
        "OK"
    );
    let (_, new_rev) = raw_set_reader_row(&mut rig, 0, Some(old_rev + 1), None).await;
    let new_reader = current_shard_reader(&rig, 0, node_id(1), inc1).await;
    assert_eq!(new_reader.assignment_revision().get(), new_rev);
    let raw_before_release = rig.raw(b"/quervant/v1/").await;
    let live_before_release = decode_live_record(&rig, &raw_before_release, node_id(1));
    let observation_before_release = integration_host_obs(&mut node_host, 672).await;
    assert!(
        observation_before_release.paused,
        "reconcile loop is paused before release"
    );
    release.notify_one();
    let settle_deadline = tokio::time::Instant::now() + Duration::from_secs(35);
    loop {
        let operations = integration_ops(&mut node_host, 673, "reader", reader0).await;
        let settled = operations
            .iter()
            .find(|operation| operation.generation == old_operation)
            .is_none_or(|operation| operation.settled || operation.phase == "RETIRING");
        let observation = integration_host_obs(&mut node_host, 674).await;
        if settled
            && observation.cycles > observation_before_release.cycles
            && observation.gate_engaged
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < settle_deadline,
            "released old operation did not settle with its host cycle: operations={operations:?} observation={observation:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let raw_after_release = rig.raw(b"/quervant/v1/").await;
    let live_after_release = decode_live_record(&rig, &raw_after_release, node_id(1));
    assert_eq!(
        live_after_release.report_seq, live_before_release.report_seq,
        "parked old completion cannot publish a stale report"
    );
    assert_eq!(
        live_after_release.reports, live_before_release.reports,
        "parked old completion leaves reports unchanged"
    );
    assert!(
        !report_has_ready_for_generation(&live_after_release.reports, 0, 2),
        "unsettled old assignment cannot report generation two ready"
    );
    let old_operations_after = integration_ops(&mut node_host, 675, "reader", reader0).await;
    if let Some(operation) = old_operations_after
        .iter()
        .find(|operation| operation.generation == old_operation)
    {
        assert!(
            operation.settled,
            "old operation is terminal: {operation:?}"
        );
        assert_eq!(
            operation.phase, "RETIRING",
            "old completion must retire without installation: {operation:?}"
        );
        assert_eq!(
            operation.outcome, "CANCELLED",
            "old completion is terminally cancelled: {operation:?}"
        );
    }
    assert_eq!(
        raw_after_release
            .iter()
            .filter(|(key, _)| key.starts_with(b"/quervant/v1/publication/"))
            .map(|(key, record)| (key.clone(), record.clone()))
            .collect::<BTreeMap<_, _>>(),
        publication_before_race
    );
    assert_activation_qpub_unchanged(&rig, &qpub_g2);
    assert_eq!(rig.fixture.list_keys(), objects_after_g2);
    let old_status = integration_status(&mut node_host, 676, "reader", reader0).await;
    assert!(
        !matches!(
            old_status.get(4).map(String::as_str),
            Some("READY") | Some("EMPTY") | Some("RELEASED")
        ),
        "old revision cannot install readiness: {old_status:?}"
    );
    assert_eq!(
        integration_search(&mut node_host, 677, "prev", "alpha")
            .await
            .last()
            .map(String::as_str),
        Some("r05-g1"),
        "held G1 pin remains readable after the old completion retires"
    );
    assert_eq!(
        integration_command(&mut node_host, 678, "PAUSE_RECONCILE\t0").await[3],
        "OK"
    );
    wait_reader_report_shard(
        &rig,
        shard_id(0),
        false,
        node_id(1),
        inc1,
        Some(new_rev),
        |o| matches!(o, ObservedReader::ReportedReady { generation: 2, .. }),
        "r05 fresh assignment rev ready",
    )
    .await;
    wait_probe_reader(
        &rig,
        &transport,
        new_reader,
        |probe| {
            matches!(
                probe,
                SlotProbeResult::Ready(binding)
                    if binding.target == SlotTarget::Committed(committed_two)
            )
        },
        "r05 fresh assignment probe",
    )
    .await;
    let raw_after_race = rig.raw(b"/quervant/v1/").await;
    let live_race = decode_live_record(&rig, &raw_after_race, node_id(1));
    assert_activation_qpub_unchanged(&rig, &qpub_g2);
    assert!(
        report_has_ready_for_generation(&live_race.reports, 0, 2),
        "fresh rev2 report remains ready"
    );
    let new_status = integration_status(&mut node_host, 72, "reader", new_reader).await;
    assert_eq!(
        new_status.get(4).map(String::as_str),
        Some("READY"),
        "{new_status:?}"
    );
    assert_eq!(new_status.get(6).map(String::as_str), Some("COMMITTED:2"));
    let new_pin = integration_pin(&mut node_host, 7301, "next", new_reader).await;
    assert_eq!(
        new_pin.get(4).map(String::as_str),
        Some("COMMITTED:2"),
        "{new_pin:?}"
    );
    assert_eq!(
        integration_search(&mut node_host, 7302, "next", "beta")
            .await
            .last()
            .map(String::as_str),
        Some("r05-g2"),
        "fresh revision-2 reader opens generation two"
    );
    assert_eq!(
        integration_unpin(&mut node_host, 7303, "next").await[3],
        "OK"
    );
    assert_eq!(
        integration_search(&mut node_host, 73, "prev", "alpha")
            .await
            .last()
            .map(String::as_str),
        Some("r05-g1")
    );

    ensure_coordinator_leader(&mut coord).await;
    // Trusted recovery barrier on the committed shard closes writer admission
    // while the previous generation remains readable by the held pin. The real
    // recovery call runs against a parent-owned Authority-scoped S3 adapter
    // through the existing RustFS relay; its exact post-close CURRENT read is
    // held so the durable closed phase and node writer fence are observable.
    let qpub_before_barrier = capture_activation_qpub(&rig);
    let recovery_before = crate::catalog::codec::RecoveryControl::decode(
        &rig.raw(b"/quervant/v1/").await[&recovery_key(shard_id(0))].value,
    )
    .expect("initial recovery control");
    assert_eq!(recovery_before.effective_generation, 1);
    let authority = RecoveryAuthorization::issue(&Principal::new(
        "publication-authority".to_owned(),
        ServiceRole::PublicationAuthority,
    ))
    .unwrap();
    let recovery_operation =
        crate::publication::RecoveryOperationId::from_source(RecoveryGeneration::new(1).unwrap())
            .unwrap();
    let authority_store = crate::host::build_s3_store(
        &proxy.endpoint,
        rig.fixture.http.region(),
        &rig.fixture.bucket,
        "",
        &rig.fixture.authority.access,
        &rig.fixture.authority.secret,
        true,
    )
    .expect("parent Authority-scoped relay store");
    let current_key = rig.fixture.layouts[0].full("authority/CURRENT");
    let (hold_store, arrived_rx) = HoldReadStore::new(authority_store, current_key, 2);
    let hold_store = Arc::new(hold_store);
    let verifier_recovery = rig.verifier.clone();
    let store_recovery = Arc::clone(&hold_store);
    let mut coord_task = coord;
    let mut recovery_task = tokio::spawn(async move {
        let result = coord_task
            .recover_generation(
                &authority,
                shard_id(0),
                recovery_operation,
                &verifier_recovery,
                store_recovery,
            )
            .await;
        (coord_task, result)
    });
    tokio::time::timeout(Duration::from_secs(30), async {
        tokio::select! {
            biased;
            arrived = arrived_rx => {
                arrived.expect("post-close CURRENT read hold arrival");
            }
            completed = &mut recovery_task => {
                let _ = completed;
                panic!("recovery completed before post-close CURRENT hold");
            }
        }
    })
    .await
    .expect("post-close CURRENT read hold timeout");
    let closed_records = rig.raw(b"/quervant/v1/").await;
    let closed_recovery = crate::catalog::codec::RecoveryControl::decode(
        &closed_records[&recovery_key(shard_id(0))].value,
    )
    .expect("closed recovery control");
    assert_eq!(closed_recovery.phase, crate::catalog::codec::PHASE_FENCING);
    assert_eq!(
        closed_recovery.operation(),
        Some(*recovery_operation.as_bytes())
    );
    assert_eq!(closed_recovery.effective_generation, 1);
    let (qpub_closed, etag_closed, pointer_closed) = read_qpub_at(&rig, 0);
    assert_eq!(qpub_closed, qpub_before_barrier[0].0);
    assert_eq!(etag_closed, qpub_before_barrier[0].1);
    assert_eq!(
        pointer_closed.state(),
        crate::publication::PointerState::Normal
    );
    assert_eq!(pointer_closed.recovery_generation().get(), 1);
    assert_eq!(
        integration_search(&mut node_host, 739, "prev", "alpha")
            .await
            .last()
            .map(String::as_str),
        Some("r05-g1"),
        "old pin remains readable while the recovery gate is durably closed"
    );
    let objects_at_close = rig.fixture.list_keys();
    let stat_before_blocked = integration_stat(&mut node_host, 740).await;
    let blocked_mutation =
        integration_mutate(&mut node_host, 741, writer0, "r05-blocked", "epsilon").await;
    assert_eq!(
        blocked_mutation.get(3).map(String::as_str),
        Some("ERR"),
        "{blocked_mutation:?}"
    );
    assert_eq!(
        blocked_mutation.get(4).map(String::as_str),
        Some("WRITER_RECOVERING"),
        "{blocked_mutation:?}"
    );
    let stat_after_blocked = integration_stat(&mut node_host, 742).await;
    assert!(
        stat_after_blocked.writer_evidence > stat_before_blocked.writer_evidence,
        "closed-gate writer refusal performs a counted recovery-evidence read"
    );
    assert_eq!(
        stat_after_blocked.writer_core_opens, stat_before_blocked.writer_core_opens,
        "closed-gate writer refusal opens no Core writer"
    );
    assert_eq!(read_qpub_at(&rig, 0).0, qpub_closed);
    assert_eq!(read_qpub_at(&rig, 0).1, etag_closed);
    assert_eq!(rig.fixture.list_keys(), objects_at_close);
    let blocked_records = rig.raw(b"/quervant/v1/").await;
    assert_eq!(
        blocked_records[&recovery_key(shard_id(0))].value,
        closed_records[&recovery_key(shard_id(0))].value
    );
    hold_store.release();
    let (coord_returned, recovery_result) =
        tokio::time::timeout(Duration::from_secs(30), recovery_task)
            .await
            .expect("recovery join timeout")
            .expect("recovery task join");
    coord = coord_returned;
    assert_eq!(
        recovery_result.expect("approved recovery barrier"),
        crate::control::RecoveryOutcome::Reopened
    );
    let pointer_barrier = read_qpub_at(&rig, 0).2;
    assert_eq!(pointer_barrier.recovery_generation().get(), 2);
    assert_eq!(
        pointer_barrier.state(),
        crate::publication::PointerState::Normal
    );
    assert_eq!(pointer_barrier.committed(), Some(committed_two));
    let recovery_after = crate::catalog::codec::RecoveryControl::decode(
        &rig.raw(b"/quervant/v1/").await[&recovery_key(shard_id(0))].value,
    )
    .expect("recovered control");
    assert_eq!(recovery_after.effective_generation, 2);
    assert_eq!(recovery_after.phase, crate::catalog::codec::PHASE_NORMAL);
    assert_eq!(
        integration_search(&mut node_host, 74, "prev", "alpha")
            .await
            .last()
            .map(String::as_str),
        Some("r05-g1")
    );
    let raw_after_barrier = rig.raw(b"/quervant/v1/").await;
    let qpub_after_barrier = capture_activation_qpub(&rig);
    assert_ne!(qpub_after_barrier, qpub_before_barrier);
    let cycles = observed_cycles(&mut node_host).await;
    let _ = wait_cycle_after(&mut node_host, cycles + 2).await;
    let raw_auto = rig.raw(b"/quervant/v1/").await;
    assert_eq!(
        raw_auto[&recovery_key(shard_id(0))],
        raw_after_barrier[&recovery_key(shard_id(0))],
        "no automatic recovery advancement"
    );
    assert_activation_qpub_unchanged(&rig, &qpub_after_barrier);
    assert_eq!(
        coord
            .recover_generation(
                &authority,
                shard_id(0),
                recovery_operation,
                &rig.verifier,
                Arc::new(rig.fixture.authority_store(0)),
            )
            .await
            .expect("idempotent recovery replay"),
        crate::control::RecoveryOutcome::AlreadyComplete
    );
    let writer_status = integration_status(&mut node_host, 75, "writer", writer0).await;
    assert_ne!(writer_status.get(4).map(String::as_str), Some("READY"));

    // Old writer work and an old-grant publication cannot advance the closed
    // or recovered target or mutate QPUB/history/objects.
    let objects_before_rejected = rig.fixture.list_keys();
    let rejected_read = integration_mutate(&mut node_host, 76, writer0, "", "").await;
    assert!(
        rejected_read.get(3).map(String::as_str) != Some("OK")
            || rejected_read.get(4).map(String::as_str) != Some("CONFIRMED"),
        "old writer admission must remain closed after barrier: {rejected_read:?}"
    );
    assert_activation_qpub_unchanged(&rig, &qpub_after_barrier);
    assert_eq!(rig.fixture.list_keys(), objects_before_rejected);
    let base_two = RemoteBaseGeneration::Committed(
        RemoteGeneration::new(2, committed_two.manifest()).unwrap(),
    );
    let stale_prepared =
        prepare_text_generation_shard(&rig, shard_id(0), base_two.clone(), "r05-stale", "gamma")
            .await;
    let objects_after_prepare = rig.fixture.list_keys();
    let stale_caller = {
        let principal = Principal::new(node_principal(1), ServiceRole::SearchNode);
        let enrollment = NodeEnrollment::new(node_principal(1), node(), inc1).unwrap();
        PublicationCaller::node(&principal, &enrollment).unwrap()
    };
    let stale_attempt = PublishAttempt::new(
        shard_id(0),
        RecoveryGeneration::new(1).unwrap(),
        grant_one.grant_id(),
        pointer_barrier.revision(),
        base_two,
        stale_prepared.candidate().clone(),
        crate::publication::PublicationId::from_bytes([0xc5; 16]).unwrap(),
    )
    .unwrap();
    assert!(
        coord
            .publish_generation(
                &stale_caller,
                stale_attempt,
                &rig.verifier,
                Arc::new(rig.fixture.authority_store(0)),
            )
            .await
            .is_err(),
        "historical old-grant attempt must not be admitted"
    );
    assert_activation_qpub_unchanged(&rig, &qpub_after_barrier);
    assert_eq!(rig.fixture.list_keys(), objects_after_prepare);

    // Finish the approved recovery sequence with a fresh generation-2 grant on
    // a fresh writer assignment revision (the old assignment remains drained)
    // and exact-generation reopen through the production Authority host.
    let old_writer_rev = writer0.assignment_revision().get();
    let (_, new_writer_rev) = raw_set_writer_row(&mut rig, 0, old_writer_rev + 1).await;
    let writer_new = current_shard_writer(&rig, 0, node_id(1), inc1).await;
    assert_eq!(writer_new.assignment_revision().get(), new_writer_rev);
    ensure_coordinator_leader(&mut coord).await;
    let grant_recovered =
        allocate_writer_grant_ready(&rig, &mut coord, shard_id(0), "i05-rec").await;
    assert_eq!(grant_recovered.recovery_generation().get(), 2);
    let installed_recovered = coord
        .install_owner(
            shard_id(0),
            grant_recovered.grant_id(),
            &rig.fixture.authority_store(0),
        )
        .await
        .expect("install recovered owner");
    let pointer_recovered = read_qpub_at(&rig, 0).2;
    assert_eq!(pointer_recovered.committed(), Some(committed_two));
    assert_eq!(pointer_recovered.recovery_generation().get(), 2);
    coord
        .resign()
        .await
        .expect("resign before recovered authority");
    let coord_config = write_two_node_coordinator_config(
        &rig,
        &config_dir,
        &workspace1,
        &workspace2,
        node1_port,
        node2_port,
        authority_port,
        &verification,
        serde_json::json!([]),
    );
    use_san_authority_leaf_coordinator(&coord_config, &server_leaf);
    let coord_child = spawn_coordinator(&coord_config);
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    wait_tcp_listener(authority_port).await;
    wait_probe_writer(
        &rig,
        &transport,
        writer_new,
        |probe| {
            matches!(
                probe,
                crate::control::lifecycle::LifecycleResult::WriterCommitted(binding)
                    if binding.target == SlotTarget::Committed(committed_two)
                        && binding.grant == grant_recovered
                        && binding.owner == installed_recovered.owner()
            )
        },
        "r05 recovered writer ready",
        None,
    )
    .await;
    let recovered =
        integration_confirmed_mutate(&mut node_host, 77, writer_new, "r05-recovered", "delta")
            .await;
    assert_eq!(
        recovered.get(4).map(String::as_str),
        Some("CONFIRMED"),
        "{recovered:?}"
    );
    assert_eq!(recovered.get(5).map(String::as_str), Some("3"));
    let pointer_three = read_qpub_at(&rig, 0).2;
    assert_eq!(pointer_three.recovery_generation().get(), 2);
    let fresh = open_fresh_reader_shard(&rig, 0, &pointer_three).await;
    for term in ["alpha", "beta", "delta"] {
        assert!(!search_keys(fresh.reader.snapshot().as_ref(), term).is_empty());
    }
    assert!(
        search_keys(fresh.reader.snapshot().as_ref(), "epsilon").is_empty(),
        "closed-gate writer refusal created no document"
    );
    drop(fresh.reader);
    fresh.workspace.close().unwrap();
    assert_eq!(
        integration_search(&mut node_host, 78, "prev", "delta")
            .await
            .get(4)
            .map(String::as_str),
        Some("0"),
        "existing G2 pin still reads only generation two"
    );
    let final_status = integration_status(&mut node_host, 79, "writer", writer_new).await;
    assert_eq!(
        final_status.get(4).map(String::as_str),
        Some("READY"),
        "{final_status:?}"
    );
    assert_eq!(final_status.get(6).map(String::as_str), Some("COMMITTED:3"));
    assert_eq!(integration_unpin(&mut node_host, 80, "prev").await[3], "OK");
    stop_coordinator(coord_child).await;
    stop_node(node_host).await;
    stop_node(node2_host).await;
    proxy.stop().await;
    rig.finish().await;
}

fn rewrite_etcd_endpoint(config: &Path, port: u16) {
    let mut value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(config).expect("read config")).expect("config json");
    let mut endpoint = value["etcd_endpoints"][0].clone();
    endpoint["endpoint"] = serde_json::json!(format!("https://127.0.0.1:{port}"));
    value["etcd_endpoints"] = serde_json::json!([endpoint]);
    write_private(config, &serde_json::to_vec(&value).unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn integration_i_real_r06_outages_cancellation_cleanup() {
    if integration_child_requested() {
        run_integration_i_child_host().await;
        return;
    }
    let (mut rig, mut coord) = prepare_two_node_both_rig("i06").await;
    let pki = rig.cluster().pki.clone();
    let inc1 = Incarnation::new(1).unwrap();
    let workspace1 = rig.fresh_workspace("i06-node1");
    let workspace2 = rig.fresh_workspace("i06-node2");
    let config_dir = rig.fresh_dir("i06-config");
    let verification = rig.fresh_dir("i06-verify");
    let node1_port = free_port();
    let node2_port = free_port();
    let authority_port = free_port();
    let (upstream_host, upstream_port) = endpoint_host_port(rig.fixture.http.endpoint());
    let storage_proxy = objectstore_proxy::Proxy::start(&upstream_host, upstream_port).await;
    let etcd_proxy = control_proxy::Proxy::start_with_limit(rig.cluster().client_port_at(0), 512)
        .await
        .expect("etcd proxy");
    let node1_config = write_two_node_config(
        &rig,
        &config_dir,
        "node1",
        1,
        0,
        &workspace1,
        &workspace2,
        &workspace1,
        node1_port,
        authority_port,
        None,
    );
    let node2_config = write_two_node_config(
        &rig,
        &config_dir,
        "node2",
        2,
        1,
        &workspace1,
        &workspace2,
        &workspace2,
        node2_port,
        authority_port,
        None,
    );
    let server_leaf = rig.cluster().pki.members[0].clone();
    use_san_authority_leaf_node(&node1_config, &server_leaf);
    use_san_authority_leaf_node(&node2_config, &server_leaf);
    rewrite_s3_endpoint(&node1_config, &storage_proxy.endpoint);
    rewrite_etcd_endpoint(&node1_config, etcd_proxy.port());
    let mut node_host = spawn_integration_node(R06_FULL_CASE, &node1_config, &[]);
    let node2_host = spawn_integration_node(R06_FULL_CASE, &node2_config, &[]);
    wait_node_live_for(&rig, node_id(1), inc1).await;
    wait_node_live_for(&rig, node_id(2), inc1).await;
    enrol_activation_node(&rig, &mut coord, node_id(1), inc1).await;
    enrol_activation_node(&rig, &mut coord, node_id(2), inc1).await;
    let (writer0, reader0) = wait_shard_assignment(&rig, &mut coord, 0, Some(node_id(1))).await;
    let reader0 = reader0.expect("node1 shard0 reader");
    assert_eq!(reader0.node_id(), node_id(1));
    let _ = wait_shard_assignment(&rig, &mut coord, 1, Some(node_id(2))).await;
    let grant0 = allocate_writer_grant_ready(&rig, &mut coord, shard_id(0), "i06").await;
    coord
        .install_owner(
            shard_id(0),
            grant0.grant_id(),
            &rig.fixture.authority_store(0),
        )
        .await
        .expect("install i06 owner");
    let transport = activation_transport(
        &rig,
        &[
            (node_id(1), inc1, node1_port, pki.nodes[0].fingerprint),
            (node_id(2), inc1, node2_port, pki.nodes[1].fingerprint),
        ],
    );
    wait_reader_report_shard(
        &rig,
        shard_id(0),
        false,
        node_id(1),
        inc1,
        Some(reader0.assignment_revision().get()),
        |o| o == ObservedReader::ReportedEmpty,
        "r06 initial empty",
    )
    .await;
    wait_probe_reader(
        &rig,
        &transport,
        reader0,
        |probe| matches!(probe, SlotProbeResult::Empty(_)),
        "r06 initial reader empty",
    )
    .await;
    wait_probe_writer(
        &rig,
        &transport,
        writer0,
        |probe| {
            matches!(
                probe,
                crate::control::lifecycle::LifecycleResult::WriterEmpty(_)
            )
        },
        "r06 initial writer empty",
        Some(WriterDiagnostics {
            phase: "initial_empty",
            node: &mut node_host,
            proxy: &etcd_proxy,
        }),
    )
    .await;
    ensure_coordinator_leader(&mut coord).await;
    coord
        .resign()
        .await
        .expect("resign before coordinator host");
    let coord_config = write_two_node_coordinator_config(
        &rig,
        &config_dir,
        &workspace1,
        &workspace2,
        node1_port,
        node2_port,
        authority_port,
        &verification,
        serde_json::json!([]),
    );
    use_san_authority_leaf_coordinator(&coord_config, &server_leaf);
    let coord_child = spawn_coordinator(&coord_config);
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    wait_tcp_listener(authority_port).await;

    // Generation one, then hold a real pin while a bounded generation-two
    // materialization is forwarded to real RustFS and its manifest response is
    // held at the storage relay boundary.
    let g1 = integration_confirmed_mutate(&mut node_host, 90, writer0, "r06-g1", "alpha").await;
    assert_eq!(g1.get(4).map(String::as_str), Some("CONFIRMED"), "{g1:?}");
    wait_reader_report_shard(
        &rig,
        shard_id(0),
        false,
        node_id(1),
        inc1,
        Some(reader0.assignment_revision().get()),
        |o| matches!(o, ObservedReader::ReportedReady { generation: 1, .. }),
        "r06 G1 ready",
    )
    .await;
    let pin_g1 = integration_pin(&mut node_host, 91, "g1", reader0).await;
    assert_eq!(
        pin_g1.get(4).map(String::as_str),
        Some("COMMITTED:1"),
        "{pin_g1:?}"
    );
    stop_coordinator(coord_child).await;
    acquire(&mut coord).await;
    let release_materialization = Arc::new(tokio::sync::Notify::new());
    storage_proxy.add_rule_with_header(
        objectstore_proxy::Rule {
            method: "GET".to_owned(),
            key_contains: "manifests/g-0000000000000002".to_owned(),
            nth: 1,
            fault: objectstore_proxy::Fault::ForwardThenHold {
                checkpoint: "r06-g2-manifest-held".to_owned(),
                release: Arc::clone(&release_materialization),
            },
        },
        "authorization",
        &rig.fixture.reader.access,
    );
    let baseline_manifest_status =
        storage_proxy.upstream_observed_status("GET", "manifests/g-0000000000000002", 200);
    let baseline_gets = storage_proxy.observed("GET", "manifests/g-0000000000000002");
    let pointer2 =
        publish_document_shard(&rig, &mut coord, 0, grant0, inc1, "r06-g2", "beta", 0xb2).await;
    assert_eq!(pointer2.committed().unwrap().generation().get(), 2);
    let committed2 = pointer2.committed().unwrap();
    let park_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while !storage_proxy.checkpoint_hit("r06-g2-manifest-held")
        || storage_proxy.upstream_observed_status("GET", "manifests/g-0000000000000002", 200)
            <= baseline_manifest_status
    {
        assert!(
            tokio::time::Instant::now() < park_deadline,
            "bounded materialization did not receive a held real manifest response"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        storage_proxy.observed("GET", "manifests/g-0000000000000002") > baseline_gets,
        "real manifest GET was observed"
    );
    let stat_held = integration_stat(&mut node_host, 92).await;
    assert!(
        stat_held.unsettled >= 1,
        "held materialization must be unsettled: {stat_held:?}"
    );
    assert!(
        stat_held.held_reader_slots >= 1 && stat_held.held_materialization_slots >= 1,
        "held materialization must retain reader and materialization charges"
    );
    let raw_parked = rig.raw(b"/quervant/v1/").await;
    let live_parked = decode_live_record(&rig, &raw_parked, node());
    assert!(!report_has_ready_for_generation(&live_parked.reports, 0, 2));
    assert!(!report_has_released(&live_parked.reports, 0));
    assert_eq!(
        integration_search(&mut node_host, 93, "g1", "alpha")
            .await
            .last()
            .map(String::as_str),
        Some("r06-g1"),
        "existing G1 pin remains readable while G2 materialization is held"
    );
    let qpub_g2 = capture_activation_qpub(&rig);
    assert_eq!(
        read_qpub_at(&rig, 0)
            .2
            .committed()
            .unwrap()
            .generation()
            .get(),
        2
    );
    assert_activation_qpub_unchanged(&rig, &qpub_g2);

    // Arm failed cleanup before cancelling the exact reader assignment while
    // the real transfer response is still held. Cancellation must close
    // readiness, retain charges and never fabricate Ready/Released.
    assert_eq!(
        integration_command(&mut node_host, 931, "PAUSE_RECONCILE\t1").await[3],
        "OK"
    );
    // Keep the injected cleanup failure armed across automatic settlement and
    // in-flight reconcile retries so the quarantine is observable until the
    // explicit owned retry clears the fault injection.
    assert_eq!(
        integration_command(&mut node_host, 94, "FAIL_CLEANUP\treader\t64").await[3],
        "OK"
    );
    let drain_assignment = current_shard_reader(&rig, 0, node_id(1), inc1).await;
    let drain_rev = drain_assignment.assignment_revision().get();
    let cancel_frame = integration_command(
        &mut node_host,
        941,
        &format!(
            "CANCEL_READER\t{}\t{}\t{}\t{}",
            drain_assignment.shard().shard(),
            drain_assignment.node_id().get(),
            drain_assignment.incarnation().get(),
            drain_rev,
        ),
    )
    .await;
    assert_eq!(
        cancel_frame.get(2).map(String::as_str),
        Some("CANCEL_READER"),
        "{cancel_frame:?}"
    );
    assert_eq!(
        cancel_frame.get(3).map(String::as_str),
        Some("OK"),
        "{cancel_frame:?}"
    );
    let stat_cancelled = integration_stat(&mut node_host, 942).await;
    assert!(
        stat_cancelled.unsettled >= 1,
        "cancelled transfer must remain unsettled while response is held"
    );
    assert!(
        stat_cancelled.held_reader_slots >= 1,
        "cancelled transfer must retain its reader charge"
    );
    assert!(stat_cancelled.pins >= 1, "held pin retains its charge");
    let raw_cancelled = rig.raw(b"/quervant/v1/").await;
    let live_cancelled = decode_live_record(&rig, &raw_cancelled, node());
    assert!(!report_has_ready_for_generation(
        &live_cancelled.reports,
        0,
        2
    ));
    assert!(!report_has_released(&live_cancelled.reports, 0));
    let cancelled_status =
        integration_status(&mut node_host, 943, "reader", drain_assignment).await;
    assert!(
        !matches!(
            cancelled_status.get(4).map(String::as_str),
            Some("READY") | Some("EMPTY")
        ),
        "cancelled reader must decide readiness closed: {cancelled_status:?}"
    );
    assert_eq!(
        integration_search(&mut node_host, 944, "g1", "alpha")
            .await
            .last()
            .map(String::as_str),
        Some("r06-g1"),
        "old pin remains readable during cancellation"
    );

    release_materialization.notify_one();
    let drain_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let stat_failed = loop {
        let stat = integration_stat(&mut node_host, 95).await;
        if stat.cleanup_pending {
            break stat;
        }
        let status = integration_status(&mut node_host, 951, "reader", drain_assignment).await;
        assert_ne!(
            status.get(4).map(String::as_str),
            Some("READY"),
            "cancelled reader must decide readiness closed: {status:?}"
        );
        assert!(
            tokio::time::Instant::now() < drain_deadline,
            "failed cleanup did not retain quarantine"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert!(
        stat_failed.cleanup_pending,
        "failed cleanup must retain quarantine"
    );
    assert!(stat_failed.pins >= 1, "held pin retains its charge");
    assert!(
        stat_failed.held_reader_slots >= 1,
        "quarantine retains its charge"
    );
    let raw_drain = rig.raw(b"/quervant/v1/").await;
    let live_drain = decode_live_record(&rig, &raw_drain, node());
    assert!(!report_has_ready_for_generation(&live_drain.reports, 0, 2));
    assert!(
        !report_has_released(&live_drain.reports, 0),
        "failed cleanup cannot report Released"
    );
    let blocked_pin = integration_pin(&mut node_host, 96, "blocked", drain_assignment).await;
    assert_eq!(
        blocked_pin.get(3).map(String::as_str),
        Some("ERR"),
        "{blocked_pin:?}"
    );
    assert_eq!(
        integration_command(&mut node_host, 961, "CLEAR_CLEANUP\treader").await[3],
        "OK"
    );
    let retry = integration_command(
        &mut node_host,
        97,
        &format!(
            "RETRY_CLEANUP\treader\t{}\t{}\t{}\t{}",
            drain_assignment.shard().shard(),
            drain_assignment.node_id().get(),
            drain_assignment.incarnation().get(),
            drain_assignment.assignment_revision().get(),
        ),
    )
    .await;
    assert_eq!(retry.get(3).map(String::as_str), Some("OK"), "{retry:?}");
    let stat_retried = integration_stat(&mut node_host, 98).await;
    assert!(
        !stat_retried.cleanup_pending,
        "owned retry clears cleanup quarantine"
    );
    assert_eq!(
        integration_search(&mut node_host, 99, "g1", "alpha")
            .await
            .last()
            .map(String::as_str),
        Some("r06-g1"),
        "previous pin remains readable through cancellation and drain"
    );
    let (_, restored_rev) = raw_set_reader_row(&mut rig, 0, Some(drain_rev + 1), None).await;
    let restored = current_shard_reader(&rig, 0, node_id(1), inc1).await;
    assert_eq!(restored.assignment_revision().get(), restored_rev);
    assert_eq!(
        integration_command(&mut node_host, 932, "PAUSE_RECONCILE\t0").await[3],
        "OK"
    );
    wait_reader_report_shard(
        &rig,
        shard_id(0),
        false,
        node_id(1),
        inc1,
        Some(restored_rev),
        |o| matches!(o, ObservedReader::ReportedReady { generation: 2, .. }),
        "r06 restored reader ready",
    )
    .await;
    wait_probe_reader(
        &rig,
        &transport,
        restored,
        |probe| {
            matches!(
                probe,
                SlotProbeResult::Ready(binding)
                    if binding.target == SlotTarget::Committed(committed2)
            )
        },
        "r06 restored reader probe",
    )
    .await;
    let pin_g2 = integration_pin(&mut node_host, 991, "g2", restored).await;
    assert_eq!(
        pin_g2.get(4).map(String::as_str),
        Some("COMMITTED:2"),
        "{pin_g2:?}"
    );
    assert_eq!(
        integration_search(&mut node_host, 992, "g2", "beta")
            .await
            .last()
            .map(String::as_str),
        Some("r06-g2"),
        "restored reader opens and reads the fresh generation two document"
    );
    assert_eq!(integration_unpin(&mut node_host, 993, "g2").await[3], "OK");
    assert_eq!(integration_unpin(&mut node_host, 100, "g1").await[3], "OK");
    let drain_release = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let stat = integration_stat(&mut node_host, 1001).await;
        if stat.pins == 0 && !stat.cleanup_pending && stat.queued == 0 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < drain_release,
            "old pin cleanup did not settle"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let raw_drain_released = rig.raw(b"/quervant/v1/").await;
    let live_drain_released = decode_live_record(&rig, &raw_drain_released, node());
    assert!(
        !report_has_released(&live_drain_released.reports, 0),
        "cancelled reader must not fabricate Released"
    );
    let qpub_after_drain = capture_activation_qpub(&rig);
    assert_activation_qpub_unchanged(&rig, &qpub_after_drain);

    // Storage temporarily unavailable: one real materialization receives a
    // completed local 503, records the typed exact-assignment failure, and its
    // next real manifest retry is held before delivery. No false readiness is
    // visible while that retry is held; release then completes G3.
    ensure_coordinator_leader(&mut coord).await;
    let raw_before_g3 = rig.raw(b"/quervant/v1/").await;
    let live_before_g3 = decode_live_record(&rig, &raw_before_g3, node());
    let stat_before_storage = integration_stat(&mut node_host, 5200).await;
    let failure_before_storage = integration_read_failure(&mut node_host, 5201, restored).await;
    let baseline_local_503 =
        storage_proxy.locally_observed_status("GET", "manifests/g-0000000000000003", 503);
    let baseline_manifest_200 =
        storage_proxy.upstream_observed_status("GET", "manifests/g-0000000000000003", 200);
    // The bounded Core transfer retries a transient 503 twice (three attempts
    // total) inside one reader materialization; each failing attempt consumes
    // one completed local 503 before the host admits its next fresh reader
    // retry, which is the held real manifest GET below.
    for _ in 0..3 {
        storage_proxy.add_rule_with_header(
            objectstore_proxy::Rule {
                method: "GET".to_owned(),
                key_contains: "manifests/g-0000000000000003".to_owned(),
                nth: 1,
                fault: objectstore_proxy::Fault::Return503,
            },
            "authorization",
            &rig.fixture.reader.access,
        );
    }
    let release_g3_retry = Arc::new(tokio::sync::Notify::new());
    storage_proxy.add_rule_with_header(
        objectstore_proxy::Rule {
            method: "GET".to_owned(),
            key_contains: "manifests/g-0000000000000003".to_owned(),
            nth: 1,
            fault: objectstore_proxy::Fault::ForwardThenHold {
                checkpoint: "r06-g3-retry-held".to_owned(),
                release: Arc::clone(&release_g3_retry),
            },
        },
        "authorization",
        &rig.fixture.reader.access,
    );
    let pointer3 =
        publish_document_shard(&rig, &mut coord, 0, grant0, inc1, "r06-g3", "gamma", 0xb3).await;
    assert_eq!(pointer3.committed().unwrap().generation().get(), 3);
    let (qpub_g3_bytes, qpub_g3_etag, _) = read_qpub_at(&rig, 0);
    let storage_deadline = tokio::time::Instant::now() + Duration::from_secs(35);
    loop {
        let completed_503 =
            storage_proxy.locally_observed_status("GET", "manifests/g-0000000000000003", 503)
                >= baseline_local_503 + 3;
        let typed_failure = integration_read_failure(&mut node_host, 5202, restored).await;
        let typed_failure_ok = typed_failure.as_ref().is_some_and(|(sequence, token)| {
            failure_before_storage
                .as_ref()
                .is_none_or(|(before, _)| sequence > before)
                && token == "OPEN_FAILED"
        });
        let held_retry = storage_proxy.checkpoint_hit("r06-g3-retry-held")
            && storage_proxy.upstream_observed_status("GET", "manifests/g-0000000000000003", 200)
                > baseline_manifest_200;
        if completed_503 && typed_failure_ok && held_retry {
            break;
        }
        assert!(
            tokio::time::Instant::now() < storage_deadline,
            "storage outage boundary not observed: completed_503={completed_503} failure={typed_failure:?} held_retry={held_retry}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let raw_outage = rig.raw(b"/quervant/v1/").await;
    let live_outage = decode_live_record(&rig, &raw_outage, node());
    assert_eq!(
        live_outage.report_seq, live_before_g3.report_seq,
        "held storage retry cannot publish a stale report sequence"
    );
    assert_eq!(
        live_outage.reports, live_before_g3.reports,
        "held storage retry leaves the live report unchanged"
    );
    assert!(!report_has_ready_for_generation(&live_outage.reports, 0, 3));
    assert!(!report_has_released(&live_outage.reports, 0));
    let status_held_g3 = integration_status(&mut node_host, 5203, "reader", restored).await;
    assert!(
        !matches!(
            status_held_g3.get(4).map(String::as_str),
            Some("READY") | Some("EMPTY") | Some("RELEASED")
        ),
        "held storage retry must not fabricate reader readiness: {status_held_g3:?}"
    );
    let stat_held_g3 = integration_stat(&mut node_host, 5204).await;
    let held_g3_ops = integration_ops(&mut node_host, 5210, "reader", restored).await;
    assert!(
        held_g3_ops
            .iter()
            .any(|operation| operation.phase == "OPENING" && !operation.settled),
        "held G3 retry owns one unsettled opening operation: {held_g3_ops:?}"
    );
    assert_eq!(
        stat_held_g3.reader_core_opens,
        stat_before_storage.reader_core_opens + 2,
        "failed materialization and held retry each performed one bounded open: before={stat_before_storage:?} held={stat_held_g3:?}"
    );
    assert!(
        stat_held_g3.unsettled >= 1 && stat_held_g3.held_reader_slots >= 1,
        "held G3 retry retains its operation and reader charge: {stat_held_g3:?}"
    );
    let (qpub_held_bytes, qpub_held_etag, pointer_held) = read_qpub_at(&rig, 0);
    assert_eq!(qpub_held_bytes, qpub_g3_bytes);
    assert_eq!(qpub_held_etag, qpub_g3_etag);
    assert_eq!(pointer_held.committed().unwrap().generation().get(), 3);
    release_g3_retry.notify_one();
    wait_reader_report_shard(
        &rig,
        shard_id(0),
        false,
        node_id(1),
        inc1,
        Some(restored_rev),
        |o| matches!(o, ObservedReader::ReportedReady { generation: 3, .. }),
        "r06 G3 opens after temporary storage outage",
    )
    .await;
    let stat_after_storage = integration_stat(&mut node_host, 5205).await;
    assert_eq!(
        stat_after_storage.reader_core_opens, stat_held_g3.reader_core_opens,
        "releasing the held materialization reuses its already opened Core attempt"
    );
    let fresh3 = open_fresh_reader_shard(&rig, 0, &pointer3).await;
    assert_eq!(
        search_keys(fresh3.reader.snapshot().as_ref(), "gamma"),
        vec!["r06-g3"]
    );
    drop(fresh3.reader);
    fresh3.workspace.close().unwrap();

    // Control temporarily unavailable: pause and prove the background
    // reconcile gate is engaged before partitioning node etcd. The real
    // mutation must attempt fresh writer control evidence and fail with the
    // exact typed WRITER_PROOF without Core or publication effects.
    ensure_coordinator_leader(&mut coord).await;
    coord
        .resign()
        .await
        .expect("resign for control authority host");
    let coord_config = write_two_node_coordinator_config(
        &rig,
        &config_dir,
        &workspace1,
        &workspace2,
        node1_port,
        node2_port,
        authority_port,
        &verification,
        serde_json::json!([]),
    );
    use_san_authority_leaf_coordinator(&coord_config, &server_leaf);
    let coord_child = spawn_coordinator(&coord_config);
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    wait_tcp_listener(authority_port).await;
    assert_eq!(
        integration_command(&mut node_host, 5300, "PAUSE_RECONCILE\t1").await[3],
        "OK"
    );
    let gate_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let observation = integration_host_obs(&mut node_host, 5301).await;
        if observation.paused
            && observation.gate_engaged
            && observation.reconcile_attempts == observation.reconcile_completions
            && observation.control_view_attempts == observation.control_view_completions
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < gate_deadline,
            "background reconcile gate did not engage before partition: {observation:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let before_outage = rig.raw(b"/quervant/v1/").await;
    let live_before_outage = decode_live_record(&rig, &before_outage, node());
    let qpub_before_outage = capture_activation_qpub(&rig);
    let objects_before_outage = rig.fixture.list_keys();
    let stat_before_control = integration_stat(&mut node_host, 5302).await;
    let observation_before_partition = integration_host_obs(&mut node_host, 5303).await;
    let proxy_bytes_before =
        etcd_proxy.client_bytes_forwarded() + etcd_proxy.server_bytes_forwarded();
    etcd_proxy.partition().await.expect("partition node etcd");
    let control_refusal =
        integration_mutate(&mut node_host, 102, writer0, "r06-blocked", "epsilon").await;
    assert_eq!(
        control_refusal.get(3).map(String::as_str),
        Some("ERR"),
        "control outage must refuse node publication: {control_refusal:?}"
    );
    assert_eq!(
        control_refusal.get(4).map(String::as_str),
        Some("WRITER_PROOF"),
        "control outage must produce the exact typed writer proof refusal: {control_refusal:?}"
    );
    let stat_after_control = integration_stat(&mut node_host, 5304).await;
    let observation_after_control = integration_host_obs(&mut node_host, 5305).await;
    assert!(
        stat_after_control.writer_evidence > stat_before_control.writer_evidence,
        "control refusal must perform a fresh writer evidence observation: before={stat_before_control:?} after={stat_after_control:?}"
    );
    assert!(
        observation_after_control.control_connect_attempts
            > observation_before_partition.control_connect_attempts,
        "control refusal must attempt fresh control access: before={observation_before_partition:?} after={observation_after_control:?}"
    );
    assert_eq!(
        stat_after_control.writer_core_opens, stat_before_control.writer_core_opens,
        "control refusal performs zero new Core writer opens"
    );
    assert_eq!(
        stat_after_control.reader_core_opens, stat_before_control.reader_core_opens,
        "paused control refusal performs zero new Core reader opens"
    );
    assert_eq!(
        etcd_proxy.client_bytes_forwarded() + etcd_proxy.server_bytes_forwarded(),
        proxy_bytes_before,
        "no control bytes traversed the partitioned relay during the refusal"
    );
    assert_activation_qpub_unchanged(&rig, &qpub_before_outage);
    assert_eq!(rig.fixture.list_keys(), objects_before_outage);
    let raw_during_outage = rig.raw(b"/quervant/v1/").await;
    let live_during_outage = decode_live_record(&rig, &raw_during_outage, node());
    assert_eq!(
        live_during_outage.report_seq, live_before_outage.report_seq,
        "control outage fabricates no report sequence"
    );
    assert_eq!(
        live_during_outage.reports, live_before_outage.reports,
        "control outage fabricates no report"
    );
    assert!(!report_has_released(&live_during_outage.reports, 0));
    etcd_proxy.restore().await.expect("restore node etcd");
    assert_eq!(
        integration_command(&mut node_host, 5306, "PAUSE_RECONCILE\t0").await[3],
        "OK"
    );
    let restore_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let bytes = etcd_proxy.client_bytes_forwarded() + etcd_proxy.server_bytes_forwarded();
        if bytes > proxy_bytes_before {
            break;
        }
        assert!(
            tokio::time::Instant::now() < restore_deadline,
            "control path did not recover traffic"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    wait_probe_writer(
        &rig,
        &transport,
        writer0,
        |probe| {
            matches!(
                probe,
                crate::control::lifecycle::LifecycleResult::WriterCommitted(_)
            )
        },
        "r06 writer recovered after control outage",
        Some(WriterDiagnostics {
            phase: "restored_committed",
            node: &mut node_host,
            proxy: &etcd_proxy,
        }),
    )
    .await;
    let g4 = integration_confirmed_mutate(&mut node_host, 103, writer0, "r06-g4", "delta").await;
    assert_eq!(g4.get(4).map(String::as_str), Some("CONFIRMED"), "{g4:?}");
    assert_eq!(g4.get(5).map(String::as_str), Some("4"));
    let pointer4 = read_qpub_at(&rig, 0).2;
    assert_eq!(pointer4.committed().unwrap().generation().get(), 4);
    let fresh4 = open_fresh_reader_shard(&rig, 0, &pointer4).await;
    assert_eq!(
        search_keys(fresh4.reader.snapshot().as_ref(), "delta"),
        vec!["r06-g4"]
    );
    drop(fresh4.reader);
    fresh4.workspace.close().unwrap();
    let keys = rig.fixture.list_keys();
    let shard_root = rig.fixture.layouts[0].shard_root();
    assert_eq!(
        keys.iter()
            .filter(|key| key.starts_with(&format!("{shard_root}/authority/intents/g-")))
            .count(),
        4,
        "exactly four unique publication intents (no duplicate outage publication)"
    );
    assert_eq!(
        keys.iter()
            .filter(|key| key.starts_with(&format!("{shard_root}/authority/history/g-")))
            .count(),
        3
    );
    assert!(
        objects_before_outage.iter().all(|key| keys.contains(key)),
        "no committed object deleted"
    );
    let stat_end = integration_stat(&mut node_host, 104).await;
    assert!(!stat_end.cleanup_pending);
    assert!(stat_end.peak_reader_slots <= 2);
    assert!(stat_end.peak_writer_slots <= 2);
    assert!(stat_end.peak_materialization_slots <= 2);
    assert!(stat_end.peak_memory_mib <= 4096);
    assert!(stat_end.peak_workspace_mib <= 8192);
    stop_coordinator(coord_child).await;
    stop_node(node_host).await;
    stop_node(node2_host).await;
    etcd_proxy.stop().await.expect("stop etcd proxy");
    storage_proxy.stop().await;
    rig.finish().await;
    run_r06_queue_saturation().await;
}

fn set_node_share_queue_items(config: &Path, queue_items: u64) {
    let mut value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(config).expect("read node config"))
            .expect("node config json");
    if let Some(entries) = value
        .get_mut("capacity_roster")
        .and_then(serde_json::Value::as_array_mut)
    {
        for entry in entries {
            if let Some(share) = entry
                .get_mut("share")
                .and_then(serde_json::Value::as_object_mut)
            {
                share.insert("queue_items".to_owned(), serde_json::json!(queue_items));
            }
        }
    }
    write_private(config, &serde_json::to_vec(&value).unwrap());
}

async fn raw_remove_node_assignments(
    rig: &mut ParentRig,
    node_id_value: NodeId,
    incarnation: Incarnation,
) {
    let state_key = b"/quervant/v1/control/state";
    let pair = rig
        .cluster_mut()
        .root()
        .try_exact(state_key)
        .await
        .expect("raw state read")
        .expect("control state exists");
    let mut state =
        crate::control::decode_state(&pair.value, cid().as_bytes(), rig.cluster().native())
            .expect("decode control state");
    state.state_rev += 1;
    for shard in &mut state.managed[0].shards {
        shard.writer = match shard.writer {
            Some(writer)
                if writer.node_id == node_id_value && writer.incarnation == incarnation =>
            {
                None
            }
            other => other,
        };
        shard.readers.retain(|reader| {
            !(reader.node_id == node_id_value && reader.incarnation == incarnation)
        });
    }
    let encoded = crate::control::encode_state(cid().as_bytes(), rig.cluster().native(), &state);
    rig.cluster_mut()
        .root()
        .try_put(state_key, &encoded)
        .await
        .expect("raw revoked state write");
}

async fn raw_remove_reader_row(
    rig: &mut ParentRig,
    ordinal: u32,
    node_id_value: NodeId,
    incarnation: Incarnation,
) {
    let state_key = b"/quervant/v1/control/state";
    let pair = rig
        .cluster_mut()
        .root()
        .try_exact(state_key)
        .await
        .expect("raw state read")
        .expect("control state exists");
    let mut state =
        crate::control::decode_state(&pair.value, cid().as_bytes(), rig.cluster().native())
            .expect("decode control state");
    state.state_rev = state.state_rev.saturating_add(1);
    let shard = &mut state.managed[0].shards[ordinal as usize];
    shard
        .readers
        .retain(|reader| !(reader.node_id == node_id_value && reader.incarnation == incarnation));
    let encoded = crate::control::encode_state(cid().as_bytes(), rig.cluster().native(), &state);
    rig.cluster_mut()
        .root()
        .try_put(state_key, &encoded)
        .await
        .expect("raw removed reader state write");
}

async fn raw_restore_reader_assignment(
    rig: &mut ParentRig,
    ordinal: u32,
    node_id_value: NodeId,
    incarnation: Incarnation,
    revision: u64,
) {
    let state_key = b"/quervant/v1/control/state";
    let pair = rig
        .cluster_mut()
        .root()
        .try_exact(state_key)
        .await
        .expect("raw state read")
        .expect("control state exists");
    let mut state =
        crate::control::decode_state(&pair.value, cid().as_bytes(), rig.cluster().native())
            .expect("decode control state");
    state.state_rev = state.state_rev.saturating_add(1).max(revision);
    let shard = &mut state.managed[0].shards[ordinal as usize];
    shard
        .readers
        .retain(|reader| !(reader.node_id == node_id_value && reader.incarnation == incarnation));
    shard.readers.push(crate::control::types::ReaderRecord {
        node_id: node_id_value,
        incarnation,
        assignment_rev: AssignmentRevision::new(revision).expect("reader revision"),
        mode: ReaderMode::Assign,
    });
    shard.readers.sort_by_key(|reader| reader.node_id);
    let encoded = crate::control::encode_state(cid().as_bytes(), rig.cluster().native(), &state);
    rig.cluster_mut()
        .root()
        .try_put(state_key, &encoded)
        .await
        .expect("raw restored state write");
}

async fn run_r06_queue_saturation() {
    let (
        mut rig,
        mut coord,
        _workspace,
        _config_dir,
        _verification,
        node_config,
        node_port,
        _authority_port,
    ) = setup_single_node_rig("i06q", true, R06_FULL_CASE).await;
    let pki = rig.cluster().pki.clone();
    let inc1 = Incarnation::new(1).unwrap();
    set_node_share_queue_items(&node_config, 1);
    let block_dir = rig.fresh_dir("i06q-block");
    let block_path = block_dir.join("release");
    let block = block_path.to_str().expect("block path").to_owned();
    let mut node_child = spawn_integration_node(
        R06_FULL_CASE,
        &node_config,
        &[("QUERVANT_HOST_INTEGRATION_BLOCK_RECONCILE", block.as_str())],
    );
    wait_node_live(&rig, inc1).await;
    enrol_live_node(&rig, &mut coord, inc1).await;
    let assignments = wait_assignments_for_node(&rig, &mut coord, node(), inc1).await;
    let grant0 = allocate_writer_grant_ready(&rig, &mut coord, shard_id(0), "i06q").await;
    coord
        .install_owner(
            shard_id(0),
            grant0.grant_id(),
            &rig.fixture.authority_store(0),
        )
        .await
        .expect("install i06q owner");
    let pointer =
        publish_document_shard(&rig, &mut coord, 0, grant0, inc1, "r06q-doc", "omega", 0xc1).await;
    let committed_doc = pointer.committed().expect("r06q committed doc");
    assert_eq!(committed_doc.generation().get(), 1);
    let qpub_before = capture_activation_qpub(&rig);
    let assignment_a = assignments[0].1;
    let assignment_b = assignments[1].1;
    let writer_b = assignments[1].0;
    assert_ne!(assignment_a, assignment_b);
    assert_eq!(assignment_a.node_id(), node());
    assert_eq!(assignment_b.node_id(), node());
    assert_eq!(assignment_a.incarnation(), inc1);
    assert_eq!(assignment_b.incarnation(), inc1);

    // Keep B out of the desired set while the host starts and establishes a
    // genuinely host-owned, pinned reader A for generation one.
    raw_remove_reader_row(&mut rig, 1, node(), inc1).await;
    std::fs::write(&block_path, b"release").expect("release reconciliation start barrier");
    wait_reader_report_shard(
        &rig,
        shard_id(0),
        false,
        node(),
        inc1,
        Some(assignment_a.assignment_revision().get()),
        |o| matches!(o, ObservedReader::ReportedReady { generation: 1, .. }),
        "r06q host-owned A ready",
    )
    .await;
    let pin_a = integration_pin(&mut node_child, 101, "a", assignment_a).await;
    assert_eq!(
        pin_a.get(4).map(String::as_str),
        Some("COMMITTED:1"),
        "{pin_a:?}"
    );
    assert_eq!(
        integration_search(&mut node_child, 102, "a", "omega")
            .await
            .last()
            .map(String::as_str),
        Some("r06q-doc")
    );
    let stat_before_b = integration_stat(&mut node_child, 103).await;
    assert_eq!(stat_before_b.pins, 1);
    let ops_a_before = integration_ops(&mut node_child, 104, "reader", assignment_a).await;
    let a_generation = ops_a_before
        .iter()
        .find(|operation| operation.phase == "ACTIVE" && operation.settled)
        .expect("host-owned A installed operation")
        .generation;

    // Arm the real reader before-dispatch witness, then add B to desired state.
    // The normal host reconcile loop must admit B into the one-item queue and
    // stop before dispatch, with no B task or Core open.
    let barrier_dir = rig.fresh_dir("i06q-barrier");
    let marker_path = barrier_dir.join("reached");
    let barrier_release = barrier_dir.join("release");
    let arm = integration_command(
        &mut node_child,
        105,
        &format!(
            "ARM_BEFORE_DISPATCH\t{}\t{}",
            marker_path.display(),
            barrier_release.display()
        ),
    )
    .await;
    assert_eq!(arm.get(3).map(String::as_str), Some("OK"), "{arm:?}");
    raw_restore_reader_assignment(
        &mut rig,
        1,
        node(),
        inc1,
        assignment_b.assignment_revision().get(),
    )
    .await;
    let marker_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while !marker_path.exists() {
        assert!(
            tokio::time::Instant::now() < marker_deadline,
            "host B admission did not reach pre-dispatch barrier"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let ops_b_queued = integration_ops(&mut node_child, 106, "reader", assignment_b).await;
    assert_eq!(
        ops_b_queued.len(),
        1,
        "host-admitted B owns one queued operation: {ops_b_queued:?}"
    );
    assert_eq!(ops_b_queued[0].phase, "QUEUED");
    assert!(!ops_b_queued[0].settled);
    assert_eq!(ops_b_queued[0].outcome, "NONE");
    let b_generation = ops_b_queued[0].generation;
    let stat_saturated = integration_stat(&mut node_child, 107).await;
    assert_eq!(stat_saturated.queued, 1, "one-item queue holds host B");
    assert_eq!(stat_saturated.pins, 1, "A's pin remains charged");
    assert_eq!(
        stat_saturated.tasks_started, stat_before_b.tasks_started,
        "queued B starts no task before dispatch"
    );
    assert_eq!(
        stat_saturated.reader_core_opens, stat_before_b.reader_core_opens,
        "queued B opens no Core reader before dispatch"
    );
    assert_eq!(
        integration_search(&mut node_child, 108, "a", "omega")
            .await
            .last()
            .map(String::as_str),
        Some("r06q-doc"),
        "A remains readable while B is queued"
    );

    // Separate direct-owner one-over control: a distinct desired writer
    // assignment cannot occupy the saturated queue and creates no record/task.
    let ops_writer_b = integration_ops(&mut node_child, 109, "writer", writer_b).await;
    assert!(
        ops_writer_b.is_empty(),
        "writer overflow target has no retained record before the probe: {ops_writer_b:?}"
    );
    let overflow = integration_command(
        &mut node_child,
        110,
        &format!(
            "ADMIT_PROVISIONAL\twriter\t{}\t{}\t{}\t{}",
            writer_b.shard().shard(),
            writer_b.node_id().get(),
            writer_b.incarnation().get(),
            writer_b.assignment_revision().get(),
        ),
    )
    .await;
    assert_eq!(
        overflow.get(2).map(String::as_str),
        Some("ADMIT"),
        "{overflow:?}"
    );
    assert_eq!(
        overflow.get(3).map(String::as_str),
        Some("ERR"),
        "{overflow:?}"
    );
    assert_eq!(
        overflow.get(4).map(String::as_str),
        Some("QUEUE_FULL"),
        "direct-owner one-over admission is QUEUE_FULL: {overflow:?}"
    );
    let stat_overflow = integration_stat(&mut node_child, 111).await;
    assert_eq!(stat_overflow.queued, 1);
    assert_eq!(stat_overflow.pins, 1);
    assert_eq!(
        stat_overflow.tasks_started, stat_saturated.tasks_started,
        "rejected owner overflow starts no task"
    );
    assert_eq!(
        stat_overflow.reader_core_opens,
        stat_saturated.reader_core_opens
    );
    assert_eq!(
        stat_overflow.writer_core_opens,
        stat_saturated.writer_core_opens
    );
    let ops_b_after_overflow = integration_ops(&mut node_child, 112, "reader", assignment_b).await;
    assert_eq!(
        ops_b_after_overflow.len(),
        1,
        "direct overflow probe leaves queued B untouched: {ops_b_after_overflow:?}"
    );
    assert_eq!(ops_b_after_overflow[0].generation, b_generation);
    assert_eq!(ops_b_after_overflow[0].phase, "QUEUED");
    let ops_writer_after = integration_ops(&mut node_child, 113, "writer", writer_b).await;
    assert!(
        ops_writer_after.is_empty(),
        "rejected owner overflow creates no record: {ops_writer_after:?}"
    );

    // Remove both reader assignments from raw desired state while the host
    // call for B is still held in its pre-dispatch window.
    let raw_before_removal = rig.raw(b"/quervant/v1/").await;
    let live_before_removal = decode_live_record(&rig, &raw_before_removal, node());
    raw_remove_reader_row(&mut rig, 0, node(), inc1).await;
    raw_remove_reader_row(&mut rig, 1, node(), inc1).await;
    let obs_before_release = integration_host_obs(&mut node_child, 114).await;
    std::fs::write(&barrier_release, b"release").expect("release before-dispatch barrier");
    let retirement_deadline = tokio::time::Instant::now() + Duration::from_secs(35);
    loop {
        let ops_b = integration_ops(&mut node_child, 115, "reader", assignment_b).await;
        let ops_a = integration_ops(&mut node_child, 116, "reader", assignment_a).await;
        let observation = integration_host_obs(&mut node_child, 117).await;
        let b_terminal = ops_b.is_empty()
            || ops_b
                .iter()
                .all(|operation| operation.settled || operation.phase == "RETIRING");
        let a_retired = ops_a.iter().any(|operation| {
            operation.generation == a_generation
                && operation.phase == "RETIRING"
                && operation.settled
                && operation.pins == 1
                && operation.outcome == "CANCELLED"
        });
        if b_terminal && a_retired && observation.cycles >= obs_before_release.cycles + 2 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < retirement_deadline,
            "normal host stale retirement did not complete: ops_b={ops_b:?} ops_a={ops_a:?} observation={observation:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let ops_b_retired = integration_ops(&mut node_child, 118, "reader", assignment_b).await;
    if let Some(operation) = ops_b_retired
        .iter()
        .find(|op| op.generation == b_generation)
    {
        assert!(
            operation.settled,
            "retired B operation is settled: {operation:?}"
        );
        assert_eq!(
            operation.phase, "RETIRING",
            "released B must not install readiness: {operation:?}"
        );
        assert_eq!(operation.outcome, "CANCELLED");
    }
    let stat_retired = integration_stat(&mut node_child, 119).await;
    assert_eq!(stat_retired.queued, 0, "host retirement drains the queue");
    assert_eq!(
        stat_retired.pins, 1,
        "A's old pin is preserved until explicit unpin"
    );
    assert_eq!(
        stat_retired.reader_core_opens, stat_saturated.reader_core_opens,
        "B retirement performs no unauthorized Core open"
    );
    let raw_retired = rig.raw(b"/quervant/v1/").await;
    let live_retired = decode_live_record(&rig, &raw_retired, node());
    assert_eq!(
        live_retired.report_seq, live_before_removal.report_seq,
        "host stale retirement fabricates no report sequence"
    );
    assert_eq!(
        live_retired.reports, live_before_removal.reports,
        "host stale retirement fabricates no report"
    );
    assert!(!report_has_released(&live_retired.reports, 0));
    let retired_status_a = integration_status(&mut node_child, 120, "reader", assignment_a).await;
    assert!(
        !matches!(
            retired_status_a.get(4).map(String::as_str),
            Some("READY") | Some("EMPTY") | Some("RELEASED")
        ),
        "retired A cannot keep local readiness while pinned: {retired_status_a:?}"
    );
    let transport = integration_transport(
        &rig,
        &pki.coord_a,
        pki.nodes[0].fingerprint,
        node(),
        inc1,
        node_port,
    );
    let retired_probe = transport
        .reader_slot_probe()
        .probe(
            &SlotProbeRequest::new(rig.cluster().native(), assignment_a, None)
                .expect("retired A probe request"),
        )
        .await;
    assert!(
        matches!(retired_probe, SlotProbeResult::Unavailable),
        "retired A must not report a positive lifecycle probe: {retired_probe:?}"
    );
    assert_eq!(
        integration_search(&mut node_child, 121, "a", "omega")
            .await
            .last()
            .map(String::as_str),
        Some("r06q-doc"),
        "A's old pin remains readable after host retirement"
    );

    // Explicit unpin drives exact owned release of the retired A identity.
    assert_eq!(integration_unpin(&mut node_child, 122, "a").await[3], "OK");
    let release_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let stat = integration_stat(&mut node_child, 123).await;
        let ops_a = integration_ops(&mut node_child, 124, "reader", assignment_a).await;
        if ops_a.is_empty()
            && stat.pins == 0
            && stat.queued == 0
            && stat.unsettled == 0
            && !stat.cleanup_pending
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < release_deadline,
            "retired A did not release after unpin: stat={stat:?} ops_a={ops_a:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let released_status_a = integration_status(&mut node_child, 125, "reader", assignment_a).await;
    assert_eq!(
        released_status_a.get(4).map(String::as_str),
        Some("RELEASED"),
        "retired A is exactly released after unpin: {released_status_a:?}"
    );

    // Restore a fresh assignment revision and prove its report, probe, pin and
    // document while authority/QPUB remain exact.
    let restored_rev = assignment_a.assignment_revision().get() + 1;
    raw_restore_reader_assignment(&mut rig, 0, node(), inc1, restored_rev).await;
    let restored = integration_assignment(
        AssignmentRole::Reader,
        0,
        node().get(),
        inc1.get(),
        restored_rev,
    )
    .unwrap();
    wait_reader_report_shard(
        &rig,
        shard_id(0),
        false,
        node(),
        inc1,
        Some(restored_rev),
        |o| matches!(o, ObservedReader::ReportedReady { generation: 1, .. }),
        "r06q restored document ready",
    )
    .await;
    wait_probe_reader(
        &rig,
        &transport,
        restored,
        |probe| {
            matches!(
                probe,
                SlotProbeResult::Ready(binding)
                    if binding.target == SlotTarget::Committed(committed_doc)
            )
        },
        "r06q restored document probe",
    )
    .await;
    let pin = integration_pin(&mut node_child, 126, "q", restored).await;
    assert_eq!(
        pin.get(4).map(String::as_str),
        Some("COMMITTED:1"),
        "{pin:?}"
    );
    assert_eq!(
        integration_search(&mut node_child, 127, "q", "omega")
            .await
            .last()
            .map(String::as_str),
        Some("r06q-doc")
    );
    assert_eq!(integration_unpin(&mut node_child, 128, "q").await[3], "OK");
    assert_activation_qpub_unchanged(&rig, &qpub_before);
    let stat_end = integration_stat(&mut node_child, 129).await;
    assert!(!stat_end.cleanup_pending);
    assert!(stat_end.peak_reader_slots <= 2);
    assert!(stat_end.peak_writer_slots <= 2);
    assert!(stat_end.peak_materialization_slots <= 2);
    assert!(stat_end.peak_memory_mib <= 8192);
    assert!(stat_end.peak_workspace_mib <= 8192);
    stop_node(node_child).await;
    rig.finish().await;
}

async fn spawn_fake_http_upstream() -> (u16, tokio::task::JoinHandle<()>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind fake upstream");
    let port = listener.local_addr().expect("fake upstream addr").port();
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let mut buffer = [0u8; 8192];
            let _ = stream.read(&mut buffer).await;
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .await;
            let _ = stream.flush().await;
        }
    });
    (port, task)
}

#[tokio::test]
async fn integration_proxy_completed_503_and_retained_delay_permit() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (upstream_port, upstream) = spawn_fake_http_upstream().await;
    let proxy = objectstore_proxy::Proxy::start("127.0.0.1", upstream_port).await;
    let endpoint = proxy
        .endpoint
        .strip_prefix("http://")
        .expect("proxy endpoint")
        .to_owned();
    proxy.add_rule(objectstore_proxy::Rule {
        method: "GET".to_owned(),
        key_contains: "manifest-503".to_owned(),
        nth: 1,
        fault: objectstore_proxy::Fault::Return503,
    });
    let mut stream = tokio::net::TcpStream::connect(&endpoint)
        .await
        .expect("connect proxy");
    stream
        .write_all(b"GET /manifest-503 HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .expect("write 503 request");
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .await
        .expect("read 503 response");
    assert!(
        String::from_utf8_lossy(&response).starts_with("HTTP/1.1 503"),
        "local 503 response delivered"
    );
    assert_eq!(proxy.observed("GET", "manifest-503"), 1);
    assert_eq!(
        proxy.locally_observed_status("GET", "manifest-503", 503),
        1,
        "completed local 503 write is counted"
    );
    assert_eq!(
        proxy.upstream_observed_status("GET", "manifest-503", 200),
        0,
        "local fault never reached upstream"
    );

    let release = Arc::new(tokio::sync::Notify::new());
    proxy.add_rule(objectstore_proxy::Rule {
        method: "GET".to_owned(),
        key_contains: "manifest-held".to_owned(),
        nth: 1,
        fault: objectstore_proxy::Fault::DelayUntil(Arc::clone(&release)),
    });
    release.notify_one();
    let mut stream = tokio::net::TcpStream::connect(&endpoint)
        .await
        .expect("connect proxy held");
    stream
        .write_all(b"GET /manifest-held HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .expect("write held request");
    let mut response = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), stream.read_to_end(&mut response))
        .await
        .expect("retained release permit must not block")
        .expect("read held response");
    assert!(String::from_utf8_lossy(&response).starts_with("HTTP/1.1 200"));
    assert_eq!(
        proxy.upstream_observed_status("GET", "manifest-held", 200),
        1
    );

    proxy.add_rule_with_header(
        objectstore_proxy::Rule {
            method: "GET".to_owned(),
            key_contains: "manifest-filtered".to_owned(),
            nth: 1,
            fault: objectstore_proxy::Fault::Return503,
        },
        "authorization",
        "reader-key",
    );
    for (authorization, expected) in [
        ("writer-key", "HTTP/1.1 200"),
        ("reader-key", "HTTP/1.1 503"),
    ] {
        let mut stream = tokio::net::TcpStream::connect(&endpoint)
            .await
            .expect("connect proxy filtered");
        stream
            .write_all(
                format!(
                    "GET /manifest-filtered HTTP/1.1\r\nHost: localhost\r\nAuthorization: {authorization}\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .expect("write filtered request");
        let mut response = Vec::new();
        stream
            .read_to_end(&mut response)
            .await
            .expect("read filtered response");
        assert!(
            String::from_utf8_lossy(&response).starts_with(expected),
            "authorization {authorization} expected {expected}"
        );
    }
    assert_eq!(
        proxy.locally_observed_status("GET", "manifest-filtered", 503),
        1
    );
    assert_eq!(proxy.observed("GET", "manifest-filtered"), 2);
    proxy.stop().await;
    upstream.abort();
    let _ = upstream.await;
}

#[tokio::test]
async fn listener_support_stop_propagates_panics_and_reaps_delayed_tasks() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    // Normal relay: one forwarded connection, every owned child settles and
    // the port can be rebound before reuse.
    let (upstream_port, upstream) = spawn_fake_http_upstream().await;
    let relay = CountingForwardRelay::start(upstream_port).await;
    let relay_port = relay.port();
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", relay_port))
        .await
        .expect("connect relay");
    stream
        .write_all(
            b"GET /listener-control HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        )
        .await
        .expect("write relay request");
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .await
        .expect("read relay response");
    assert!(String::from_utf8_lossy(&response).starts_with("HTTP/1.1 200"));
    assert_eq!(relay.accepted(), 1);
    assert_eq!(relay.forwarded(), 1);
    drop(stream);
    tokio::time::timeout(Duration::from_secs(2), async {
        while relay.active_children() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("normal relay child settled");
    assert_fixture_port_in_use(relay_port).await;
    let relay_children = Arc::clone(&relay.active_children);
    relay.stop().await.expect("normal relay stop");
    assert_eq!(
        relay_children.load(Ordering::SeqCst),
        0,
        "normal relay settled every owned child before stop returned"
    );
    let rebound = bind_reusable_rebound(relay_port, "normal relay");
    drop(rebound);

    // Injected child panic is propagated after bounded child cleanup.
    let panicking = CountingForwardRelay::start_with_options(
        upstream_port,
        RelayOptions {
            panic_child: true,
            fail_child: false,
            cancel_delay: None,
        },
    )
    .await;
    let panic_port = panicking.port();
    assert_fixture_port_in_use(panic_port).await;
    let panic_children = Arc::clone(&panicking.active_children);
    let _ = tokio::net::TcpStream::connect(("127.0.0.1", panic_port)).await;
    tokio::time::timeout(Duration::from_secs(2), async {
        while !panicking.task.is_finished() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("relay child panic finishes the task");
    let error = panicking
        .stop()
        .await
        .expect_err("child panic must propagate");
    assert!(error.contains("panic"), "{error}");
    assert_eq!(
        panic_children.load(Ordering::SeqCst),
        0,
        "panicking relay settled its owned child"
    );
    let rebound = bind_reusable_rebound(panic_port, "panicking relay");
    drop(rebound);

    // Injected relay child error is likewise propagated after child cleanup.
    let failing = CountingForwardRelay::start_with_options(
        upstream_port,
        RelayOptions {
            panic_child: false,
            fail_child: true,
            cancel_delay: None,
        },
    )
    .await;
    let failing_port = failing.port();
    assert_fixture_port_in_use(failing_port).await;
    let failing_children = Arc::clone(&failing.active_children);
    let _ = tokio::net::TcpStream::connect(("127.0.0.1", failing_port)).await;
    tokio::time::timeout(Duration::from_secs(2), async {
        while !failing.task.is_finished() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("relay child failure finishes the task");
    let error = failing
        .stop()
        .await
        .expect_err("child failure must propagate");
    assert!(error.contains("scripted relay child failure"), "{error}");
    assert_eq!(
        failing_children.load(Ordering::SeqCst),
        0,
        "failing relay settled its owned child"
    );
    let rebound = bind_reusable_rebound(failing_port, "failing relay");
    drop(rebound);

    // Delayed cancellation exceeds the stop timeout; the retained task is
    // aborted and reaped, its children settle and its listener port is free.
    let delayed = CountingForwardRelay::start_with_options(
        upstream_port,
        RelayOptions {
            panic_child: false,
            fail_child: false,
            cancel_delay: Some(Duration::from_secs(10)),
        },
    )
    .await;
    let delayed_port = delayed.port();
    assert_fixture_port_in_use(delayed_port).await;
    let delayed_children = Arc::clone(&delayed.active_children);
    let mut delayed_stream = tokio::net::TcpStream::connect(("127.0.0.1", delayed_port))
        .await
        .expect("connect delayed relay");
    delayed_stream
        .write_all(b"GET /delayed HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .expect("write delayed request");
    tokio::time::timeout(Duration::from_secs(2), async {
        while delayed.active_children() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("delayed relay own child active");
    assert_fixture_port_in_use(delayed_port).await;
    let error = delayed
        .stop_with_timeout(Duration::from_millis(50))
        .await
        .expect_err("delayed cancellation must time out");
    assert!(
        error.contains("timed out") && error.contains("reaped"),
        "{error}"
    );
    drop(delayed_stream);
    tokio::time::timeout(Duration::from_secs(2), async {
        while delayed_children.load(Ordering::SeqCst) != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("aborted relay owned child settled");
    let rebound = bind_reusable_rebound(delayed_port, "aborted relay");
    drop(rebound);

    // Refusing listener normal, panic and delayed cancellation controls.
    let listener = RefusingTcpListener::start(0).await;
    let free = listener.port();
    assert_fixture_port_in_use(free).await;
    let stream = tokio::net::TcpStream::connect(("127.0.0.1", free))
        .await
        .expect("connect refusing listener");
    drop(stream);
    tokio::time::timeout(Duration::from_secs(2), async {
        while listener.accepted() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("refusing listener accepted");
    assert_fixture_port_in_use(free).await;
    listener.stop().await.expect("normal listener stop");
    let rebound = bind_reusable_rebound(free, "normal refusing listener");
    drop(rebound);

    let panicking = RefusingTcpListener::start_with_options(
        0,
        ListenerOptions {
            panic_on_accept: true,
            cancel_delay: None,
        },
    )
    .await;
    let panic_port = panicking.port();
    assert_fixture_port_in_use(panic_port).await;
    let _ = tokio::net::TcpStream::connect(("127.0.0.1", panic_port)).await;
    tokio::time::timeout(Duration::from_secs(2), async {
        while !panicking.task.is_finished() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("panicking listener finishes its task");
    let error = panicking
        .stop()
        .await
        .expect_err("listener panic must propagate");
    assert!(error.contains("panic"), "{error}");
    let rebound = bind_reusable_rebound(panic_port, "panicking refusing listener");
    drop(rebound);

    let delayed = RefusingTcpListener::start_with_options(
        0,
        ListenerOptions {
            panic_on_accept: false,
            cancel_delay: Some(Duration::from_secs(10)),
        },
    )
    .await;
    let delayed_port = delayed.port();
    assert_fixture_port_in_use(delayed_port).await;
    let error = delayed
        .stop_with_timeout(Duration::from_millis(50))
        .await
        .expect_err("delayed listener cancellation must time out");
    assert!(
        error.contains("timed out") && error.contains("reaped"),
        "{error}"
    );
    let rebound = bind_reusable_rebound(delayed_port, "aborted refusing listener");
    drop(rebound);

    upstream.abort();
    let _ = upstream.await;
}
