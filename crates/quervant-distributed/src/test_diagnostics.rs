//! Private observations for a single exact test invocation. The runner
//! validates these again before retaining any data. Never send error messages,
//! child output, paths, keys, request contents or credentials.

use std::io::Write;

use quervant_core::index::IndexError;
use quervant_core::storage::{StorageError, StorageOp};
use serde_json::{Value, json};

pub(crate) fn record(event: Value) {
    let Some(path) = std::env::var_os("QUERVANT_TEST_OBSERVATIONS") else {
        return;
    };
    // The runner pre-creates a fresh 0600 file inside a private directory.
    // Do not create or truncate a file, follow links or wait for a pipe.
    use rustix::fs::{Mode, OFlags, open};
    let flags = OFlags::WRONLY | OFlags::APPEND | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let Ok(fd) = open(path, flags, Mode::empty()) else {
        return;
    };
    let mut file = std::fs::File::from(fd);
    let Ok(metadata) = file.metadata() else {
        return;
    };
    let line = format!("{event}\n");
    if metadata.is_file() && metadata.len().saturating_add(line.len() as u64) <= 16384 {
        let _ = file.write_all(line.as_bytes());
    }
}

pub(crate) fn bootstrap(phase: &'static str) {
    record(json!({"kind": "bootstrap", "phase": phase}));
}

pub(crate) fn prepare(key: &str, error: &IndexError) -> Value {
    use std::io::ErrorKind;

    let document = match key {
        "alpha" | "beta" | "gamma" => key,
        _ => "other",
    };
    let mut storage_op = "none";
    let mut io = "none";
    let cause = match error {
        IndexError::Storage(storage) => match storage {
            StorageError::Io { operation, source } => {
                storage_op = match operation {
                    StorageOp::Open => "open",
                    StorageOp::Create => "create",
                    StorageOp::CreateDir => "mkdir",
                    StorageOp::Read => "read",
                    StorageOp::Write => "write",
                    StorageOp::Sync => "sync",
                    StorageOp::Rename => "rename",
                    StorageOp::DirSync => "dir_sync",
                    StorageOp::Delete => "delete",
                    StorageOp::Exists => "exists",
                    StorageOp::AtomicWrite => "atomic_write",
                    StorageOp::CacheFill => "cache_fill",
                    _ => "other",
                };
                io = match source.kind() {
                    ErrorKind::TimedOut => "timeout",
                    ErrorKind::PermissionDenied => "denied",
                    ErrorKind::StorageFull => "space",
                    ErrorKind::ConnectionReset | ErrorKind::ConnectionRefused => "connection",
                    ErrorKind::NotFound => "missing",
                    ErrorKind::Interrupted => "interrupted",
                    _ => "other",
                };
                "io"
            }
            StorageError::NotFound { .. } => "not_found",
            StorageError::AlreadyExists { .. } => "exists",
            StorageError::Corrupt { .. } => "corrupt",
            StorageError::IntegrityMismatch { .. } => "integrity",
            StorageError::LengthMismatch { .. } => "length",
            StorageError::LimitExceeded { .. } => "limit",
            StorageError::Conflict { .. } => "conflict",
            StorageError::Unsupported { .. } => "unsupported",
            StorageError::Cancelled => "cancelled",
            _ => "storage",
        },
        IndexError::ResourceLimit { .. } => "limit",
        IndexError::RemoteConflict { .. } | IndexError::ContentConflict { .. } => "conflict",
        IndexError::Cancelled => "cancelled",
        IndexError::Segment(_) => "segment",
        IndexError::PublicationPending => "publication_pending",
        IndexError::RecoveryRequired { .. } => "recovery_required",
        IndexError::InvalidCurrent { .. } => "invalid_current",
        IndexError::CorruptCommittedState { .. } => "corrupt",
        _ => "index",
    };
    json!({
        "kind": "prepare", "document": document, "cause": cause,
        "operation": storage_op, "io": io,
    })
}

#[test]
fn prepare_observation_discards_keys_and_io_messages() {
    let error = IndexError::Storage(StorageError::Io {
        operation: StorageOp::Write,
        source: std::io::Error::new(std::io::ErrorKind::TimedOut, "private detail"),
    });
    assert_eq!(
        prepare("private key", &error),
        json!({
            "kind": "prepare", "document": "other", "cause": "io",
            "operation": "write", "io": "timeout",
        })
    );
}

/// Record one closed test-phase/outcome observation for a future failure.
pub(crate) fn case_probe(phase: &'static str, outcome: &'static str) {
    record(json!({
        "kind": "case_probe",
        "phase": phase,
        "outcome": outcome,
    }));
}

/// Closed category for one typed publication call result.
pub(crate) fn publication_call_category(
    result: &crate::service::application::PublicationCallResult,
) -> &'static str {
    use crate::service::application::PublicationCallResult as Result;
    match result {
        Result::Completed(outcome) => reconcile_outcome_category(outcome),
        Result::Failed(error) => publish_error_category(error),
        Result::Cancelled => "cancelled",
    }
}

/// Closed category for one reconciliation outcome.
pub(crate) fn reconcile_outcome_category(
    outcome: &crate::publication::ReconcileOutcome,
) -> &'static str {
    use crate::publication::ReconcileOutcome as Outcome;
    match outcome {
        Outcome::CommittedCurrent => "committed_current",
        Outcome::CommittedHistorical => "committed_historical",
        Outcome::Conflict { .. } => "conflict",
        Outcome::Rejected => "rejected",
        Outcome::OutcomeUnknown => "outcome_unknown",
    }
}

/// Closed category for one publication failure.
pub(crate) fn publish_error_category(error: &crate::publication::PublishError) -> &'static str {
    use crate::publication::PublishError as Error;
    match error {
        Error::NotAuthorized(_) => "failed_not_authorized",
        Error::NotAdmitted(_) => "failed_not_admitted",
        Error::Candidate(_) => "failed_candidate",
        Error::Metadata(_) => "failed_metadata",
        Error::Deadline => "failed_deadline",
        Error::Unavailable => "failed_unavailable",
        Error::OutcomeUnknown => "failed_outcome_unknown",
    }
}

/// Closed category for one RPC client call error without formatting content.
pub(crate) fn call_error_category(error: &crate::rpc::client::CallError) -> &'static str {
    use crate::rpc::client::{CallError as Error, ProtocolViolation, TransportFailure};
    match error {
        Error::LocalValidation(_) => "call_error_local_validation",
        Error::Remote(_) => "call_error_remote",
        Error::Transport(failure) => match failure {
            TransportFailure::Connect => "call_error_transport_connect",
            TransportFailure::TlsOrConnect => "call_error_transport_tls_or_connect",
            TransportFailure::Status(_) => "call_error_transport_status",
            TransportFailure::Deadline => "call_error_transport_deadline",
            TransportFailure::Closed => "call_error_transport_closed",
        },
        Error::ProtocolViolation(violation) => match violation {
            ProtocolViolation::Reply => "call_error_protocol_reply",
            ProtocolViolation::Transcript => "call_error_protocol_transcript",
        },
    }
}
