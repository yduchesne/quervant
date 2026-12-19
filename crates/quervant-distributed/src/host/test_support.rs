//! Private in-crate test observer hooks for D05-G2 host acceptance.
//!
//! Compiled only into the `cfg(test)` lib build. The hooks are never part of
//! production RPC, telemetry or configuration. They expose one bounded latest
//! cycle snapshot (a watch channel, not an event queue) and deterministic
//! blocking fronts for shutdown/abort regression cases.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{Notify, watch};

/// One test-only quarantine ownership decision observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QuarantineDecision {
    EarlyDrop,
    Settled,
    Retained,
}

impl QuarantineDecision {
    pub(crate) const fn tag(self) -> &'static str {
        match self {
            Self::EarlyDrop => "EARLY_DROP",
            Self::Settled => "SETTLED",
            Self::Retained => "RETAINED",
        }
    }
}

struct QuarantineLog {
    events: VecDeque<(u64, QuarantineDecision)>,
    next_sequence: u64,
}

static QUARANTINE_OBSERVATIONS: Mutex<QuarantineLog> = Mutex::new(QuarantineLog {
    events: VecDeque::new(),
    next_sequence: 0,
});
static QUARANTINE_NOTIFY: Notify = Notify::const_new();

/// One bounded latest completed-cycle snapshot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct HostCycleSnapshot {
    pub(crate) cycles: u64,
    pub(crate) report_attempts: u64,
    pub(crate) records: usize,
    pub(crate) queued: usize,
    pub(crate) unsettled_tasks: usize,
    pub(crate) pins: u32,
    pub(crate) predispatch_calls: u32,
    pub(crate) active_calls: u32,
    pub(crate) tasks_started: u64,
    pub(crate) released: u64,
    pub(crate) peak_reader_slots: u64,
    pub(crate) peak_writer_slots: u64,
    pub(crate) peak_materialization_slots: u64,
    pub(crate) peak_memory_mib: u64,
    pub(crate) peak_workspace_mib: u64,
    pub(crate) reader_core_opens: u64,
    pub(crate) reader_qpub_reads: u64,
    pub(crate) reader_evidence_observations: u64,
    pub(crate) writer_core_opens: u64,
    pub(crate) writer_qpub_reads: u64,
    pub(crate) writer_evidence_observations: u64,
    pub(crate) authority_channels: u64,
    pub(crate) control_view_attempts: u64,
    pub(crate) control_view_completions: u64,
    pub(crate) control_connect_attempts: u64,
    pub(crate) control_physical_dials: u64,
    pub(crate) membership_attempts: u64,
    pub(crate) membership_completions: u64,
    pub(crate) reconcile_attempts: u64,
    pub(crate) reconcile_completions: u64,
}

impl HostCycleSnapshot {
    /// Render one fixed, bounded, tab-separated test frame line.
    pub(crate) fn to_frame(self) -> String {
        format!(
            "QVCYCLE\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            self.cycles,
            self.report_attempts,
            self.records,
            self.queued,
            self.unsettled_tasks,
            self.pins,
            self.predispatch_calls,
            self.active_calls,
            self.tasks_started,
            self.released,
            self.peak_reader_slots,
            self.peak_writer_slots,
            self.peak_materialization_slots,
            self.peak_memory_mib,
            self.peak_workspace_mib,
            self.reader_core_opens,
            self.reader_qpub_reads,
            self.reader_evidence_observations,
            self.writer_core_opens,
            self.writer_qpub_reads,
            self.writer_evidence_observations,
            self.authority_channels,
            self.control_view_attempts,
            self.control_view_completions,
            self.control_connect_attempts,
            self.control_physical_dials,
            self.membership_attempts,
            self.membership_completions,
            self.reconcile_attempts,
            self.reconcile_completions,
        )
    }

    /// Parse one fixed test frame line; any malformed frame is `None`.
    pub(crate) fn parse_frame(line: &str) -> Option<Self> {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() != 31 || parts[0] != "QVCYCLE" {
            return None;
        }
        let number = |index: usize| parts[index].parse::<u64>().ok();
        Some(Self {
            cycles: number(1)?,
            report_attempts: number(2)?,
            records: usize::try_from(number(3)?).ok()?,
            queued: usize::try_from(number(4)?).ok()?,
            unsettled_tasks: usize::try_from(number(5)?).ok()?,
            pins: u32::try_from(number(6)?).ok()?,
            predispatch_calls: u32::try_from(number(7)?).ok()?,
            active_calls: u32::try_from(number(8)?).ok()?,
            tasks_started: number(9)?,
            released: number(10)?,
            peak_reader_slots: number(11)?,
            peak_writer_slots: number(12)?,
            peak_materialization_slots: number(13)?,
            peak_memory_mib: number(14)?,
            peak_workspace_mib: number(15)?,
            reader_core_opens: number(16)?,
            reader_qpub_reads: number(17)?,
            reader_evidence_observations: number(18)?,
            writer_core_opens: number(19)?,
            writer_qpub_reads: number(20)?,
            writer_evidence_observations: number(21)?,
            authority_channels: number(22)?,
            control_view_attempts: number(23)?,
            control_view_completions: number(24)?,
            control_connect_attempts: number(25)?,
            control_physical_dials: number(26)?,
            membership_attempts: number(27)?,
            membership_completions: number(28)?,
            reconcile_attempts: number(29)?,
            reconcile_completions: number(30)?,
        })
    }
}

/// Maximum bounded loop-attempt records retained for one host phase.
pub(crate) const MAX_CAPTURE_ATTEMPTS: usize = 128;

/// One independent production host loop observed by the test-only capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LoopKind {
    Membership,
    View,
}

impl LoopKind {
    pub(crate) const fn frame_tag(self) -> &'static str {
        match self {
            Self::Membership => "M",
            Self::View => "V",
        }
    }

    pub(crate) fn parse_frame_tag(tag: &str) -> Option<Self> {
        match tag {
            "M" => Some(Self::Membership),
            "V" => Some(Self::View),
            _ => None,
        }
    }

    const fn index(self) -> usize {
        match self {
            Self::Membership => 0,
            Self::View => 1,
        }
    }

    const fn steady_delay_us(self) -> u64 {
        match self {
            Self::Membership => 1_000_000,
            Self::View => 250_000,
        }
    }
}

/// Result class recorded for one completed loop attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LoopResultClass {
    Pending,
    Success,
    Recoverable,
    Busy,
    Fatal,
}

impl LoopResultClass {
    const fn frame_tag(self) -> &'static str {
        match self {
            Self::Pending => "P",
            Self::Success => "S",
            Self::Recoverable => "R",
            Self::Busy => "B",
            Self::Fatal => "F",
        }
    }

    fn parse_frame_tag(tag: &str) -> Option<Self> {
        match tag {
            "P" => Some(Self::Pending),
            "S" => Some(Self::Success),
            "R" => Some(Self::Recoverable),
            "B" => Some(Self::Busy),
            "F" => Some(Self::Fatal),
            _ => None,
        }
    }
}

/// One bounded attempt record captured from an actual host loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LoopAttemptSnapshot {
    pub(crate) id: u64,
    pub(crate) started_us: u64,
    pub(crate) completed_us: Option<u64>,
    pub(crate) class: LoopResultClass,
    pub(crate) connects: u32,
    pub(crate) physical_dials: u32,
    pub(crate) pre_armed: bool,
}

/// Bounded per-loop capture counters and attempt records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LoopCaptureSnapshot {
    pub(crate) attempts: Vec<LoopAttemptSnapshot>,
    pub(crate) in_flight: u64,
    pub(crate) peak_in_flight: u64,
    pub(crate) overflow: bool,
}

/// One sanitized phase snapshot of both host loops and connect attribution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HostCaptureSnapshot {
    pub(crate) armed: bool,
    pub(crate) overflow: bool,
    pub(crate) membership: LoopCaptureSnapshot,
    pub(crate) view: LoopCaptureSnapshot,
    pub(crate) other_connects: u64,
    pub(crate) factory_connects: u64,
    pub(crate) other_physical_dials: u64,
    pub(crate) physical_dials: u64,
    pub(crate) restore_begin_us: Option<u64>,
    pub(crate) restore_end_us: Option<u64>,
    pub(crate) authority_channels: u64,
    pub(crate) control_view_attempts: u64,
    pub(crate) control_view_completions: u64,
    pub(crate) control_connect_attempts: u64,
    pub(crate) membership_attempts: u64,
    pub(crate) membership_completions: u64,
    pub(crate) reconcile_attempts: u64,
    pub(crate) reconcile_completions: u64,
}

/// Exact reason the bounded phase capture failed its acceptance oracle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CaptureCheckError {
    NotArmed,
    MissingRestoreMarkers,
    Overflow(&'static str),
    PeakInFlight {
        kind: LoopKind,
        peak: u64,
        in_flight: u64,
    },
    PreArmed {
        kind: LoopKind,
        count: usize,
    },
    ConnectCount {
        kind: LoopKind,
        id: u64,
        connects: u32,
    },
    PhysicalDialCount {
        kind: LoopKind,
        id: u64,
        physical_dials: u32,
    },
    ConnectReconciliation {
        tagged: u64,
        other: u64,
        factory: u64,
    },
    PhysicalDialReconciliation {
        tagged: u64,
        other: u64,
        total: u64,
    },
    FatalAttempt {
        kind: LoopKind,
        id: u64,
    },
    MissingFailure {
        kind: LoopKind,
    },
    MissingRetry {
        kind: LoopKind,
    },
    UnexpectedSuccessDuringOutage {
        kind: LoopKind,
        id: u64,
    },
    DelayTooShort {
        kind: LoopKind,
        id: u64,
        required_us: u64,
        actual_us: u64,
    },
    RetryUpperBound {
        kind: LoopKind,
        observed: u64,
        allowed: u64,
    },
    MissingSuccessAfterRestore {
        kind: LoopKind,
    },
}

impl std::fmt::Display for CaptureCheckError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotArmed => write!(f, "capture was not armed"),
            Self::MissingRestoreMarkers => write!(f, "restore markers were not recorded"),
            Self::Overflow(scope) => write!(f, "capture overflowed for {scope}"),
            Self::PeakInFlight {
                kind,
                peak,
                in_flight,
            } => write!(
                f,
                "{} loop peak in-flight {peak} / current {in_flight} exceeded one",
                kind.frame_tag()
            ),
            Self::PreArmed { kind, count } => write!(
                f,
                "{} loop had {count} pre-armed in-flight attempts",
                kind.frame_tag()
            ),
            Self::ConnectCount { kind, id, connects } => write!(
                f,
                "{} loop attempt {id} had {connects} factory connects; expected exactly one",
                kind.frame_tag()
            ),
            Self::PhysicalDialCount {
                kind,
                id,
                physical_dials,
            } => write!(
                f,
                "{} loop attempt {id} had {physical_dials} physical endpoint dials; expected at most one",
                kind.frame_tag()
            ),
            Self::ConnectReconciliation {
                tagged,
                other,
                factory,
            } => write!(
                f,
                "connect reconciliation failed: tagged {tagged} + other {other} != factory {factory}"
            ),
            Self::PhysicalDialReconciliation {
                tagged,
                other,
                total,
            } => write!(
                f,
                "physical dial reconciliation failed: tagged {tagged} + other {other} != total {total}"
            ),
            Self::FatalAttempt { kind, id } => {
                write!(
                    f,
                    "{} loop attempt {id} returned a fatal error",
                    kind.frame_tag()
                )
            }
            Self::MissingFailure { kind } => {
                write!(
                    f,
                    "{} loop observed no recoverable failure",
                    kind.frame_tag()
                )
            }
            Self::MissingRetry { kind } => write!(
                f,
                "{} loop observed no retry after its first recoverable failure",
                kind.frame_tag()
            ),
            Self::UnexpectedSuccessDuringOutage { kind, id } => write!(
                f,
                "{} loop attempt {id} succeeded during the partition",
                kind.frame_tag()
            ),
            Self::DelayTooShort {
                kind,
                id,
                required_us,
                actual_us,
            } => write!(
                f,
                "{} loop attempt {id} started after {actual_us}us; required spacing {required_us}us",
                kind.frame_tag()
            ),
            Self::RetryUpperBound {
                kind,
                observed,
                allowed,
            } => write!(
                f,
                "{} loop started {observed} retries during the bounded interval; at most {allowed} fit",
                kind.frame_tag()
            ),
            Self::MissingSuccessAfterRestore { kind } => write!(
                f,
                "{} loop observed no successful attempt after relay restore",
                kind.frame_tag()
            ),
        }
    }
}

impl HostCaptureSnapshot {
    /// Render one bounded, fixed-format header and attempt lines.
    pub(crate) fn to_frames(&self) -> Vec<String> {
        let timestamp =
            |value: Option<u64>| value.map_or_else(|| "-".to_owned(), |value| value.to_string());
        let flag = |value: bool| u8::from(value);
        let mut lines =
            Vec::with_capacity(1 + self.membership.attempts.len() + self.view.attempts.len());
        lines.push(format!(
            "QVCAP\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            flag(self.armed),
            flag(self.overflow),
            self.other_connects,
            self.factory_connects,
            self.other_physical_dials,
            self.physical_dials,
            timestamp(self.restore_begin_us),
            timestamp(self.restore_end_us),
            self.membership.peak_in_flight,
            self.membership.in_flight,
            flag(self.membership.overflow),
            self.view.peak_in_flight,
            self.view.in_flight,
            flag(self.view.overflow),
            self.authority_channels,
            self.control_view_attempts,
            self.control_view_completions,
            self.control_connect_attempts,
            self.membership_attempts,
            self.membership_completions,
            self.reconcile_attempts,
            self.reconcile_completions,
        ));
        for (kind, capture) in [
            (LoopKind::Membership, &self.membership),
            (LoopKind::View, &self.view),
        ] {
            for attempt in &capture.attempts {
                lines.push(format!(
                    "QVATT\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                    kind.frame_tag(),
                    attempt.id,
                    attempt.started_us,
                    timestamp(attempt.completed_us),
                    attempt.class.frame_tag(),
                    attempt.connects,
                    attempt.physical_dials,
                    flag(attempt.pre_armed),
                ));
            }
        }
        lines
    }

    /// Parse one fixed-format capture header and its bounded attempt lines.
    pub(crate) fn parse_frames(header: &str, attempt_lines: &[String]) -> Option<Self> {
        let parts: Vec<&str> = header.split('\t').collect();
        if parts.len() != 23 || parts[0] != "QVCAP" {
            return None;
        }
        let number = |index: usize| parts[index].parse::<u64>().ok();
        let flag = |index: usize| match parts[index] {
            "0" => Some(false),
            "1" => Some(true),
            _ => None,
        };
        let timestamp = |index: usize| {
            if parts[index] == "-" {
                Some(None)
            } else {
                parts[index].parse::<u64>().ok().map(Some)
            }
        };
        let mut membership = LoopCaptureSnapshot {
            attempts: Vec::new(),
            in_flight: number(10)?,
            peak_in_flight: number(9)?,
            overflow: flag(11)?,
        };
        let mut view = LoopCaptureSnapshot {
            attempts: Vec::new(),
            in_flight: number(13)?,
            peak_in_flight: number(12)?,
            overflow: flag(14)?,
        };
        for line in attempt_lines {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() != 9 || parts[0] != "QVATT" {
                return None;
            }
            let kind = LoopKind::parse_frame_tag(parts[1])?;
            let completed_us = if parts[4] == "-" {
                None
            } else {
                Some(parts[4].parse::<u64>().ok()?)
            };
            let attempt = LoopAttemptSnapshot {
                id: parts[2].parse::<u64>().ok()?,
                started_us: parts[3].parse::<u64>().ok()?,
                completed_us,
                class: LoopResultClass::parse_frame_tag(parts[5])?,
                connects: parts[6].parse::<u32>().ok()?,
                physical_dials: parts[7].parse::<u32>().ok()?,
                pre_armed: match parts[8] {
                    "0" => false,
                    "1" => true,
                    _ => return None,
                },
            };
            let target = match kind {
                LoopKind::Membership => &mut membership,
                LoopKind::View => &mut view,
            };
            if target.attempts.len() >= MAX_CAPTURE_ATTEMPTS {
                return None;
            }
            target.attempts.push(attempt);
        }
        Some(Self {
            armed: flag(1)?,
            overflow: flag(2)?,
            other_connects: number(3)?,
            factory_connects: number(4)?,
            other_physical_dials: number(5)?,
            physical_dials: number(6)?,
            restore_begin_us: timestamp(7)?,
            restore_end_us: timestamp(8)?,
            membership,
            view,
            authority_channels: number(15)?,
            control_view_attempts: number(16)?,
            control_view_completions: number(17)?,
            control_connect_attempts: number(18)?,
            membership_attempts: number(19)?,
            membership_completions: number(20)?,
            reconcile_attempts: number(21)?,
            reconcile_completions: number(22)?,
        })
    }

    pub(crate) fn loop_capture(&self, kind: LoopKind) -> &LoopCaptureSnapshot {
        match kind {
            LoopKind::Membership => &self.membership,
            LoopKind::View => &self.view,
        }
    }

    /// Validate connect attribution plus retry and connection bounds for the
    /// short outage/recovery phase.
    pub(crate) fn validate_phase(&self) -> Result<(), CaptureCheckError> {
        if !self.armed {
            return Err(CaptureCheckError::NotArmed);
        }
        let (Some(restore_begin), Some(restore_end)) = (self.restore_begin_us, self.restore_end_us)
        else {
            return Err(CaptureCheckError::MissingRestoreMarkers);
        };
        if restore_end < restore_begin {
            return Err(CaptureCheckError::MissingRestoreMarkers);
        }
        if self.overflow || self.membership.overflow {
            return Err(CaptureCheckError::Overflow("membership"));
        }
        if self.view.overflow {
            return Err(CaptureCheckError::Overflow("view"));
        }
        let mut tagged = 0u64;
        let mut tagged_dials = 0u64;
        for (kind, capture) in [
            (LoopKind::Membership, &self.membership),
            (LoopKind::View, &self.view),
        ] {
            if capture.peak_in_flight != 1 || capture.in_flight > 1 {
                return Err(CaptureCheckError::PeakInFlight {
                    kind,
                    peak: capture.peak_in_flight,
                    in_flight: capture.in_flight,
                });
            }
            let pre_armed = capture
                .attempts
                .iter()
                .filter(|attempt| attempt.pre_armed)
                .count();
            if pre_armed > 1 {
                return Err(CaptureCheckError::PreArmed {
                    kind,
                    count: pre_armed,
                });
            }
            for attempt in &capture.attempts {
                tagged = tagged.saturating_add(u64::from(attempt.connects));
                tagged_dials = tagged_dials.saturating_add(u64::from(attempt.physical_dials));
                if attempt.connects > 1 {
                    return Err(CaptureCheckError::ConnectCount {
                        kind,
                        id: attempt.id,
                        connects: attempt.connects,
                    });
                }
                if attempt.physical_dials > 1 {
                    return Err(CaptureCheckError::PhysicalDialCount {
                        kind,
                        id: attempt.id,
                        physical_dials: attempt.physical_dials,
                    });
                }
                if attempt.completed_us.is_some()
                    && !attempt.pre_armed
                    && attempt.class != LoopResultClass::Pending
                    && attempt.connects != 1
                {
                    return Err(CaptureCheckError::ConnectCount {
                        kind,
                        id: attempt.id,
                        connects: attempt.connects,
                    });
                }
                if attempt.class == LoopResultClass::Fatal {
                    return Err(CaptureCheckError::FatalAttempt {
                        kind,
                        id: attempt.id,
                    });
                }
            }
            self.validate_loop_bounds(kind, capture, restore_begin)?;
        }
        if tagged.saturating_add(self.other_connects) != self.factory_connects {
            return Err(CaptureCheckError::ConnectReconciliation {
                tagged,
                other: self.other_connects,
                factory: self.factory_connects,
            });
        }
        if tagged_dials.saturating_add(self.other_physical_dials) != self.physical_dials {
            return Err(CaptureCheckError::PhysicalDialReconciliation {
                tagged: tagged_dials,
                other: self.other_physical_dials,
                total: self.physical_dials,
            });
        }
        Ok(())
    }

    fn validate_loop_bounds(
        &self,
        kind: LoopKind,
        capture: &LoopCaptureSnapshot,
        restore_begin: u64,
    ) -> Result<(), CaptureCheckError> {
        let mut attempts = capture.attempts.clone();
        attempts.sort_by_key(|attempt| (attempt.started_us, attempt.id));
        let Some(first_failure_index) = attempts
            .iter()
            .position(|attempt| attempt.class == LoopResultClass::Recoverable)
        else {
            return Err(CaptureCheckError::MissingFailure { kind });
        };
        let first_failure = attempts[first_failure_index];
        let Some(first_failure_end) = first_failure.completed_us else {
            return Err(CaptureCheckError::MissingFailure { kind });
        };
        if !attempts
            .iter()
            .skip(first_failure_index + 1)
            .any(|attempt| {
                attempt.started_us >= first_failure_end && attempt.started_us < restore_begin
            })
        {
            return Err(CaptureCheckError::MissingRetry { kind });
        }
        let mut consecutive = 0u32;
        for (index, attempt) in attempts.iter().enumerate() {
            // A request already in flight when the relay is restored may
            // legally complete successfully after the restore-begin marker.
            // Only an unresolved outage attempt or a success completed at or
            // before that marker contradicts the partition.
            let unexpected_outage_success = attempt.started_us < restore_begin
                && index > first_failure_index
                && match attempt.class {
                    LoopResultClass::Pending => true,
                    LoopResultClass::Success => attempt
                        .completed_us
                        .is_none_or(|completed_us| completed_us <= restore_begin),
                    _ => false,
                };
            if unexpected_outage_success {
                return Err(CaptureCheckError::UnexpectedSuccessDuringOutage {
                    kind,
                    id: attempt.id,
                });
            }
            let required_us = match attempt.class {
                LoopResultClass::Success => {
                    consecutive = 0;
                    kind.steady_delay_us()
                }
                LoopResultClass::Recoverable | LoopResultClass::Busy => {
                    consecutive = consecutive.saturating_add(1);
                    let seconds: u64 = match consecutive {
                        1 => 1,
                        2 => 2,
                        3 => 4,
                        _ => 5,
                    };
                    seconds * 1_000_000
                }
                LoopResultClass::Fatal => {
                    return Err(CaptureCheckError::FatalAttempt {
                        kind,
                        id: attempt.id,
                    });
                }
                LoopResultClass::Pending => continue,
            };
            let Some(completed_us) = attempt.completed_us else {
                continue;
            };
            if let Some(next) = attempts.get(index + 1) {
                let actual_us = next.started_us.saturating_sub(completed_us);
                if actual_us < required_us {
                    return Err(CaptureCheckError::DelayTooShort {
                        kind,
                        id: next.id,
                        required_us,
                        actual_us,
                    });
                }
            }
        }
        let interval = restore_begin.saturating_sub(first_failure_end);
        let mut allowed = 0u64;
        let mut cumulative = 0u64;
        let mut failures = 0u64;
        loop {
            let seconds: u64 = match failures {
                0 => 1,
                1 => 2,
                2 => 4,
                _ => 5,
            };
            cumulative = cumulative.saturating_add(seconds * 1_000_000);
            if cumulative > interval {
                break;
            }
            allowed = allowed.saturating_add(1);
            failures = failures.saturating_add(1);
            if failures >= MAX_CAPTURE_ATTEMPTS as u64 {
                break;
            }
        }
        let observed = attempts
            .iter()
            .filter(|attempt| {
                attempt.started_us > first_failure_end && attempt.started_us <= restore_begin
            })
            .count() as u64;
        if observed > allowed {
            return Err(CaptureCheckError::RetryUpperBound {
                kind,
                observed,
                allowed,
            });
        }
        if !attempts.iter().any(|attempt| {
            attempt.class == LoopResultClass::Success
                && attempt.started_us >= restore_begin
                && attempt.completed_us.is_some()
        }) {
            return Err(CaptureCheckError::MissingSuccessAfterRestore { kind });
        }
        Ok(())
    }
}

/// One test-only final settlement snapshot recorded by the node supervisor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct HostSettlementSnapshot {
    pub(crate) clean: bool,
    pub(crate) settled: bool,
    pub(crate) records: usize,
    pub(crate) queued: usize,
    pub(crate) unsettled_tasks: usize,
    pub(crate) pins: u32,
    pub(crate) predispatch_calls: u32,
    pub(crate) active_calls: u32,
    pub(crate) service_active_work: u64,
    pub(crate) leave_attempted: bool,
    pub(crate) leave_succeeded: bool,
}

impl HostSettlementSnapshot {
    pub(crate) fn to_frame(self) -> String {
        format!(
            "QVSETTLE\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            u8::from(self.clean),
            u8::from(self.settled),
            self.records,
            self.queued,
            self.unsettled_tasks,
            self.pins,
            self.predispatch_calls,
            self.active_calls,
            self.service_active_work,
            u8::from(self.leave_attempted),
            u8::from(self.leave_succeeded),
        )
    }

    pub(crate) fn parse_frame(line: &str) -> Option<Self> {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() != 12 || parts[0] != "QVSETTLE" {
            return None;
        }
        let number = |index: usize| parts[index].parse::<u64>().ok();
        let flag = |index: usize| match parts[index] {
            "0" => Some(false),
            "1" => Some(true),
            _ => None,
        };
        Some(Self {
            clean: flag(1)?,
            settled: flag(2)?,
            records: usize::try_from(number(3)?).ok()?,
            queued: usize::try_from(number(4)?).ok()?,
            unsettled_tasks: usize::try_from(number(5)?).ok()?,
            pins: u32::try_from(number(6)?).ok()?,
            predispatch_calls: u32::try_from(number(7)?).ok()?,
            active_calls: u32::try_from(number(8)?).ok()?,
            service_active_work: number(9)?,
            leave_attempted: flag(10)?,
            leave_succeeded: flag(11)?,
        })
    }
}

/// One test-only server worker task outcome trigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ServerTaskOutcome {
    Ok,
    Error,
    Panic,
}

/// One test-only supervisor branch observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SupervisorSelectionKind {
    Shutdown,
    Fatal,
    Server,
    Membership,
    Reconcile,
}

impl SupervisorSelectionKind {
    pub(crate) const fn frame_tag(self) -> &'static str {
        match self {
            Self::Shutdown => "SHUTDOWN",
            Self::Fatal => "FATAL",
            Self::Server => "SERVER",
            Self::Membership => "MEMBERSHIP",
            Self::Reconcile => "RECONCILE",
        }
    }
}

struct CaptureActiveAttempt {
    id: u64,
    started_us: u64,
    captured: bool,
    pre_armed: bool,
}

struct CaptureLoopState {
    attempts: Vec<LoopAttemptSnapshot>,
    active: Option<CaptureActiveAttempt>,
    in_flight: u64,
    peak_in_flight: u64,
    overflow: bool,
    next_id: u64,
}

impl CaptureLoopState {
    fn new() -> Self {
        Self {
            attempts: Vec::new(),
            active: None,
            in_flight: 0,
            peak_in_flight: 0,
            overflow: false,
            next_id: 1,
        }
    }
}

struct HostCaptureState {
    armed: bool,
    overflow: bool,
    restore_begin_us: Option<u64>,
    restore_end_us: Option<u64>,
    loops: [CaptureLoopState; 2],
    other_connects: u64,
    factory_connects: u64,
    other_physical_dials: u64,
    physical_dials: u64,
}

impl HostCaptureState {
    fn new() -> Self {
        Self {
            armed: false,
            overflow: false,
            restore_begin_us: None,
            restore_end_us: None,
            loops: [CaptureLoopState::new(), CaptureLoopState::new()],
            other_connects: 0,
            factory_connects: 0,
            other_physical_dials: 0,
            physical_dials: 0,
        }
    }
}

#[derive(Clone, Copy)]
struct CaptureAttribution {
    kind: LoopKind,
    id: u64,
}

tokio::task_local! {
    static CAPTURE_ATTRIBUTION: CaptureAttribution;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BlockPoint {
    Membership,
    Reconcile,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LoopFault {
    Return,
    Panic,
}

/// One isolated test-only one-shot R05 negative-control injection mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum R05ControlMode {
    ExtraDial,
    SkipReconcileWait,
}

impl R05ControlMode {
    pub(crate) const fn tag(self) -> &'static str {
        match self {
            Self::ExtraDial => "EXTRA_DIAL",
            Self::SkipReconcileWait => "SKIP_WAIT",
        }
    }
}

/// Bounded observation proving the one-shot control fired only after a
/// completed recoverable view failure and retry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct R05TriggerObservation {
    pub(crate) mode: R05ControlMode,
    pub(crate) first_failure_id: u64,
    pub(crate) retry_id: u64,
    pub(crate) trigger_attempt_id: u64,
}

impl R05TriggerObservation {
    pub(crate) fn to_frame(self) -> String {
        format!(
            "QVTRIG\t{}\t{}\t{}\t{}",
            self.mode.tag(),
            self.first_failure_id,
            self.retry_id,
            self.trigger_attempt_id
        )
    }
}

#[derive(Default)]
struct R05ControlState {
    mode: Option<R05ControlMode>,
    first_failure_id: Option<u64>,
    retry_id: Option<u64>,
    armed: bool,
    triggered: bool,
    observation: Option<R05TriggerObservation>,
}

pub(crate) struct HostTestHooks {
    pub(crate) block_membership_file: Option<PathBuf>,
    pub(crate) block_reconcile_file: Option<PathBuf>,
    pub(crate) pause_membership_after_register: Option<PathBuf>,
    membership_fault: Option<(PathBuf, LoopFault)>,
    reconcile_fault: Option<(PathBuf, LoopFault)>,
    latest: watch::Sender<Option<HostCycleSnapshot>>,
    authority_channels: AtomicU64,
    control_view_attempts: AtomicU64,
    control_view_completions: AtomicU64,
    control_connect_attempts: AtomicU64,
    control_physical_dials: AtomicU64,
    membership_attempts: AtomicU64,
    membership_completions: AtomicU64,
    reconcile_attempts: AtomicU64,
    reconcile_completions: AtomicU64,
    epoch: tokio::time::Instant,
    capture: Mutex<HostCaptureState>,
    r05_control: Mutex<R05ControlState>,
    settlement: Mutex<Option<HostSettlementSnapshot>>,
    server_fault_enabled: bool,
    server_trigger: Mutex<Option<ServerTaskOutcome>>,
    server_notify: Notify,
    supervisor_selection: Mutex<Option<(SupervisorSelectionKind, u64)>>,
    instruction_attempts: AtomicU64,
    instruction_events: Mutex<VecDeque<String>>,
    instruction_notify: Notify,
    emit_quarantine_frames: bool,
    emit_assignment_frames: bool,
    reader_probe_witness: Option<Arc<ReaderProbeWitness>>,
}

const MAX_INSTRUCTION_EVENTS: usize = 64;

impl HostTestHooks {
    pub(crate) fn new(
        block_membership_file: Option<PathBuf>,
        block_reconcile_file: Option<PathBuf>,
    ) -> Self {
        let (latest, _) = watch::channel(None);
        Self {
            block_membership_file,
            block_reconcile_file,
            pause_membership_after_register: None,
            membership_fault: None,
            reconcile_fault: None,
            latest,
            authority_channels: AtomicU64::new(0),
            control_view_attempts: AtomicU64::new(0),
            control_view_completions: AtomicU64::new(0),
            control_connect_attempts: AtomicU64::new(0),
            control_physical_dials: AtomicU64::new(0),
            membership_attempts: AtomicU64::new(0),
            membership_completions: AtomicU64::new(0),
            reconcile_attempts: AtomicU64::new(0),
            reconcile_completions: AtomicU64::new(0),
            epoch: tokio::time::Instant::now(),
            capture: Mutex::new(HostCaptureState::new()),
            r05_control: Mutex::new(R05ControlState::default()),
            settlement: Mutex::new(None),
            server_fault_enabled: false,
            server_trigger: Mutex::new(None),
            server_notify: Notify::new(),
            supervisor_selection: Mutex::new(None),
            instruction_attempts: AtomicU64::new(0),
            instruction_events: Mutex::new(VecDeque::new()),
            instruction_notify: Notify::new(),
            emit_quarantine_frames: false,
            emit_assignment_frames: false,
            reader_probe_witness: None,
        }
    }

    pub(crate) fn with_quarantine_frames(mut self) -> Self {
        self.emit_quarantine_frames = true;
        self
    }

    pub(crate) fn with_assignment_frames(mut self) -> Self {
        self.emit_assignment_frames = true;
        self
    }

    pub(crate) fn with_reader_probe_witness(mut self, witness: Arc<ReaderProbeWitness>) -> Self {
        self.reader_probe_witness = Some(witness);
        self
    }

    fn reader_probe_witness(&self) -> Option<Arc<ReaderProbeWitness>> {
        self.reader_probe_witness.clone()
    }

    pub(crate) fn with_server_trigger(mut self) -> Self {
        self.server_fault_enabled = true;
        self
    }

    pub(crate) fn with_r05_control(self, mode: R05ControlMode) -> Self {
        self.r05_control.lock().expect("r05 control lock").mode = Some(mode);
        self
    }

    fn now_us(&self) -> u64 {
        let micros = tokio::time::Instant::now()
            .saturating_duration_since(self.epoch)
            .as_micros();
        u64::try_from(micros).unwrap_or(u64::MAX)
    }

    fn arm_capture(&self) {
        let mut capture = self.capture.lock().expect("host capture lock");
        if capture.armed {
            return;
        }
        capture.armed = true;
        for loop_capture in &mut capture.loops {
            let Some(active) = loop_capture.active.as_mut() else {
                continue;
            };
            if active.captured {
                continue;
            }
            if loop_capture.attempts.len() < MAX_CAPTURE_ATTEMPTS {
                let id = active.id;
                let started_us = active.started_us;
                loop_capture.attempts.push(LoopAttemptSnapshot {
                    id,
                    started_us,
                    completed_us: None,
                    class: LoopResultClass::Pending,
                    connects: 0,
                    physical_dials: 0,
                    pre_armed: true,
                });
                active.captured = true;
                active.pre_armed = true;
                loop_capture.in_flight = loop_capture.in_flight.saturating_add(1);
                loop_capture.peak_in_flight =
                    loop_capture.peak_in_flight.max(loop_capture.in_flight);
            } else {
                loop_capture.overflow = true;
            }
        }
    }

    fn begin_loop_attempt(&self, kind: LoopKind) -> u64 {
        let now = self.now_us();
        let mut capture = self.capture.lock().expect("host capture lock");
        let armed = capture.armed;
        let loop_capture = &mut capture.loops[kind.index()];
        let id = loop_capture.next_id;
        loop_capture.next_id = loop_capture.next_id.saturating_add(1);
        let mut captured = false;
        if armed {
            if loop_capture.attempts.len() < MAX_CAPTURE_ATTEMPTS {
                loop_capture.attempts.push(LoopAttemptSnapshot {
                    id,
                    started_us: now,
                    completed_us: None,
                    class: LoopResultClass::Pending,
                    connects: 0,
                    physical_dials: 0,
                    pre_armed: false,
                });
                captured = true;
                loop_capture.in_flight = loop_capture.in_flight.saturating_add(1);
                loop_capture.peak_in_flight =
                    loop_capture.peak_in_flight.max(loop_capture.in_flight);
            } else {
                loop_capture.overflow = true;
            }
        }
        loop_capture.active = Some(CaptureActiveAttempt {
            id,
            started_us: now,
            captured,
            pre_armed: false,
        });
        id
    }

    fn complete_loop_attempt(&self, kind: LoopKind, id: u64, class: LoopResultClass) {
        self.observe_r05_loop_completion(kind, id, class);
        let now = self.now_us();
        let mut capture = self.capture.lock().expect("host capture lock");
        let armed = capture.armed;
        let loop_capture = &mut capture.loops[kind.index()];
        let active_matches = loop_capture
            .active
            .as_ref()
            .is_some_and(|active| active.id == id);
        let captured = active_matches
            && loop_capture
                .active
                .as_ref()
                .is_some_and(|active| active.captured);
        if active_matches {
            loop_capture.active = None;
        }
        if !armed || !captured {
            return;
        }
        if let Some(attempt) = loop_capture
            .attempts
            .iter_mut()
            .rev()
            .find(|attempt| attempt.id == id && attempt.class == LoopResultClass::Pending)
        {
            attempt.completed_us = Some(now);
            attempt.class = class;
        }
        loop_capture.in_flight = loop_capture.in_flight.saturating_sub(1);
    }

    fn record_capture_connect(&self) {
        let attribution = CAPTURE_ATTRIBUTION
            .try_with(|attribution| *attribution)
            .ok();
        let mut capture = self.capture.lock().expect("host capture lock");
        if !capture.armed {
            return;
        }
        capture.factory_connects = capture.factory_connects.saturating_add(1);
        if let Some(attribution) = attribution {
            let loop_capture = &mut capture.loops[attribution.kind.index()];
            if let Some(attempt) = loop_capture
                .attempts
                .iter_mut()
                .rev()
                .find(|attempt| attempt.id == attribution.id)
            {
                attempt.connects = attempt.connects.saturating_add(1);
                return;
            }
        }
        capture.other_connects = capture.other_connects.saturating_add(1);
    }

    fn record_capture_physical_dial(&self) {
        let attribution = CAPTURE_ATTRIBUTION
            .try_with(|attribution| *attribution)
            .ok();
        let mut capture = self.capture.lock().expect("host capture lock");
        if !capture.armed {
            return;
        }
        capture.physical_dials = match capture.physical_dials.checked_add(1) {
            Some(value) => value,
            None => {
                capture.overflow = true;
                u64::MAX
            }
        };
        if let Some(attribution) = attribution {
            let loop_capture = &mut capture.loops[attribution.kind.index()];
            if let Some(attempt) = loop_capture
                .attempts
                .iter_mut()
                .rev()
                .find(|attempt| attempt.id == attribution.id)
            {
                attempt.physical_dials = match attempt.physical_dials.checked_add(1) {
                    Some(value) => value,
                    None => {
                        loop_capture.overflow = true;
                        u32::MAX
                    }
                };
                return;
            }
        }
        capture.other_physical_dials = match capture.other_physical_dials.checked_add(1) {
            Some(value) => value,
            None => {
                capture.overflow = true;
                u64::MAX
            }
        };
    }

    fn mark_restore_begin(&self) -> u64 {
        let now = self.now_us();
        let mut capture = self.capture.lock().expect("host capture lock");
        capture.restore_begin_us = Some(now);
        now
    }

    fn mark_restore_end(&self) -> u64 {
        let now = self.now_us();
        let mut capture = self.capture.lock().expect("host capture lock");
        capture.restore_end_us = Some(now);
        now
    }

    fn capture_snapshot(&self) -> HostCaptureSnapshot {
        let capture = self.capture.lock().expect("host capture lock");
        let loop_snapshot = |state: &CaptureLoopState| LoopCaptureSnapshot {
            attempts: state.attempts.clone(),
            in_flight: state.in_flight,
            peak_in_flight: state.peak_in_flight,
            overflow: state.overflow,
        };
        HostCaptureSnapshot {
            armed: capture.armed,
            overflow: capture.overflow || capture.loops.iter().any(|state| state.overflow),
            membership: loop_snapshot(&capture.loops[LoopKind::Membership.index()]),
            view: loop_snapshot(&capture.loops[LoopKind::View.index()]),
            other_connects: capture.other_connects,
            factory_connects: capture.factory_connects,
            other_physical_dials: capture.other_physical_dials,
            physical_dials: capture.physical_dials,
            restore_begin_us: capture.restore_begin_us,
            restore_end_us: capture.restore_end_us,
            authority_channels: self.authority_channels(),
            control_view_attempts: self.control_view_attempts(),
            control_view_completions: self.control_view_completions(),
            control_connect_attempts: self.control_connect_attempts(),
            membership_attempts: self.membership_attempts(),
            membership_completions: self.membership_completions(),
            reconcile_attempts: self.reconcile_attempts(),
            reconcile_completions: self.reconcile_completions(),
        }
    }

    fn record_settlement(&self, snapshot: HostSettlementSnapshot) {
        *self.settlement.lock().expect("host settlement lock") = Some(snapshot);
    }

    fn settlement_snapshot(&self) -> Option<HostSettlementSnapshot> {
        *self.settlement.lock().expect("host settlement lock")
    }

    fn observe_r05_loop_completion(&self, kind: LoopKind, id: u64, class: LoopResultClass) {
        let mut state = self.r05_control.lock().expect("r05 control lock");
        if state.mode.is_none()
            || state.triggered
            || kind != LoopKind::View
            || class != LoopResultClass::Recoverable
        {
            return;
        }
        match state.first_failure_id {
            None => state.first_failure_id = Some(id),
            Some(first) if state.retry_id.is_none() && id > first => {
                state.retry_id = Some(id);
                state.armed = true;
            }
            _ => {}
        }
    }

    fn r05_extra_dial_due(&self, attribution: Option<CaptureAttribution>) -> bool {
        let Some(attribution) = attribution else {
            return false;
        };
        if attribution.kind != LoopKind::View {
            return false;
        }
        let mut state = self.r05_control.lock().expect("r05 control lock");
        if state.mode != Some(R05ControlMode::ExtraDial) || !state.armed || state.triggered {
            return false;
        }
        let Some(first_failure_id) = state.first_failure_id else {
            return false;
        };
        let Some(retry_id) = state.retry_id else {
            return false;
        };
        if attribution.id <= retry_id {
            return false;
        }
        state.triggered = true;
        state.observation = Some(R05TriggerObservation {
            mode: R05ControlMode::ExtraDial,
            first_failure_id,
            retry_id,
            trigger_attempt_id: attribution.id,
        });
        true
    }

    fn r05_skip_reconcile_wait(&self, completed_attempt_id: u64) -> bool {
        let mut state = self.r05_control.lock().expect("r05 control lock");
        if state.mode != Some(R05ControlMode::SkipReconcileWait)
            || !state.armed
            || state.triggered
            || state.retry_id != Some(completed_attempt_id)
        {
            return false;
        }
        let Some(first_failure_id) = state.first_failure_id else {
            return false;
        };
        let Some(retry_id) = state.retry_id else {
            return false;
        };
        state.triggered = true;
        state.observation = Some(R05TriggerObservation {
            mode: R05ControlMode::SkipReconcileWait,
            first_failure_id,
            retry_id,
            trigger_attempt_id: retry_id,
        });
        true
    }

    fn r05_trigger_observation(&self) -> Option<R05TriggerObservation> {
        self.r05_control
            .lock()
            .expect("r05 control lock")
            .observation
    }

    fn trigger_server_fault(&self, outcome: ServerTaskOutcome) -> bool {
        let mut trigger = self.server_trigger.lock().expect("server trigger lock");
        if trigger.is_some() {
            return false;
        }
        *trigger = Some(outcome);
        drop(trigger);
        self.server_notify.notify_one();
        true
    }

    async fn await_server_fault(&self) -> ServerTaskOutcome {
        loop {
            {
                let mut trigger = self.server_trigger.lock().expect("server trigger lock");
                if let Some(outcome) = trigger.take() {
                    return outcome;
                }
            }
            self.server_notify.notified().await;
        }
    }

    fn record_supervisor_selection(&self, kind: SupervisorSelectionKind) {
        let mut selection = self
            .supervisor_selection
            .lock()
            .expect("supervisor selection lock");
        if let Some((_, count)) = selection.as_mut() {
            *count = count.saturating_add(1);
        } else {
            *selection = Some((kind, 1));
        }
    }

    fn supervisor_selection(&self) -> Option<(SupervisorSelectionKind, u64)> {
        *self
            .supervisor_selection
            .lock()
            .expect("supervisor selection lock")
    }

    pub(crate) fn with_membership_pause(mut self, path: PathBuf) -> Self {
        self.pause_membership_after_register = Some(path);
        self
    }

    pub(crate) fn with_membership_fault(mut self, path: PathBuf, fault: LoopFault) -> Self {
        self.membership_fault = Some((path, fault));
        self
    }

    pub(crate) fn with_reconcile_fault(mut self, path: PathBuf, fault: LoopFault) -> Self {
        self.reconcile_fault = Some((path, fault));
        self
    }

    fn counter(&self, value: &AtomicU64) -> u64 {
        value.load(Ordering::SeqCst)
    }

    pub(crate) fn control_view_attempts(&self) -> u64 {
        self.counter(&self.control_view_attempts)
    }

    pub(crate) fn control_view_completions(&self) -> u64 {
        self.counter(&self.control_view_completions)
    }

    pub(crate) fn control_connect_attempts(&self) -> u64 {
        self.counter(&self.control_connect_attempts)
    }

    pub(crate) fn control_physical_dials(&self) -> u64 {
        self.counter(&self.control_physical_dials)
    }

    pub(crate) fn membership_attempts(&self) -> u64 {
        self.counter(&self.membership_attempts)
    }

    pub(crate) fn membership_completions(&self) -> u64 {
        self.counter(&self.membership_completions)
    }

    pub(crate) fn reconcile_attempts(&self) -> u64 {
        self.counter(&self.reconcile_attempts)
    }

    pub(crate) fn reconcile_completions(&self) -> u64 {
        self.counter(&self.reconcile_completions)
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<Option<HostCycleSnapshot>> {
        self.latest.subscribe()
    }

    pub(crate) fn publish(&self, snapshot: HostCycleSnapshot) {
        let _ = self.latest.send(Some(snapshot));
    }

    pub(crate) fn latest_cycle(&self) -> HostCycleSnapshot {
        self.latest.borrow().unwrap_or_default()
    }

    fn push_instruction_frame(&self, frame: String) {
        let mut events = self
            .instruction_events
            .lock()
            .expect("instruction events lock");
        if events.len() >= MAX_INSTRUCTION_EVENTS {
            events.pop_front();
        }
        events.push_back(frame);
        drop(events);
        self.instruction_notify.notify_waiters();
    }

    async fn next_instruction_frame(&self) -> String {
        loop {
            let notified = self.instruction_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(frame) = self
                .instruction_events
                .lock()
                .expect("instruction events lock")
                .pop_front()
            {
                return frame;
            }
            notified.await;
        }
    }

    pub(crate) fn authority_channels(&self) -> u64 {
        self.authority_channels.load(Ordering::SeqCst)
    }

    pub(crate) fn record_authority_channel(&self) {
        self.authority_channels.fetch_add(1, Ordering::SeqCst);
    }

    fn block_file(&self, point: BlockPoint) -> Option<&std::path::Path> {
        match point {
            BlockPoint::Membership => self.block_membership_file.as_deref(),
            BlockPoint::Reconcile => self.block_reconcile_file.as_deref(),
        }
    }
}

static ACTIVE: Mutex<Option<Arc<HostTestHooks>>> = Mutex::new(None);

pub(crate) struct HostRuntimeAccess {
    pub(crate) owner: Arc<crate::local::LocalOwner>,
    pub(crate) reader: Arc<crate::local::ReaderLifecycle<quervant_objectstore::S3ObjectStore>>,
    pub(crate) reader_store: Arc<quervant_objectstore::S3ObjectStore>,
    pub(crate) writer: Arc<crate::local::WriterLifecycle<quervant_objectstore::S3ObjectStore>>,
}

static RUNTIME_ACCESS: Mutex<Option<HostRuntimeAccess>> = Mutex::new(None);
static LIFECYCLE_SERVICE: Mutex<Option<Arc<crate::service::lifecycle::LifecycleService>>> =
    Mutex::new(None);
static INTEGRATION_RECONCILE_PAUSED: AtomicBool = AtomicBool::new(false);
static INTEGRATION_RECONCILE_GATE_ENGAGED: AtomicBool = AtomicBool::new(false);

pub(crate) struct IntegrationHostObservation {
    pub(crate) paused: bool,
    pub(crate) gate_engaged: bool,
    pub(crate) control_view_attempts: u64,
    pub(crate) control_view_completions: u64,
    pub(crate) control_connect_attempts: u64,
    pub(crate) control_physical_dials: u64,
    pub(crate) reconcile_attempts: u64,
    pub(crate) reconcile_completions: u64,
    pub(crate) authority_channels: u64,
    pub(crate) cycles: u64,
    pub(crate) report_attempts: u64,
}

pub(crate) fn begin_instruction_attempt(operation: crate::catalog::OperationId) -> u64 {
    let Some(hooks) = active() else {
        return 0;
    };
    let attempt = hooks.instruction_attempts.fetch_add(1, Ordering::SeqCst) + 1;
    hooks.push_instruction_frame(format!("QVINS\tSTART\t{attempt}\t{operation}"));
    attempt
}

pub(crate) fn finish_instruction_attempt(
    attempt: u64,
    operation: crate::catalog::OperationId,
    outcome: &str,
    detail: &str,
    advanced: bool,
) {
    let Some(hooks) = active() else {
        return;
    };
    if attempt == 0 {
        return;
    }
    hooks.push_instruction_frame(format!(
        "QVINS\tRESULT\t{attempt}\t{operation}\t{outcome}\t{detail}\t{}",
        u8::from(advanced)
    ));
}

pub(crate) async fn next_instruction_frame() -> String {
    let Some(hooks) = active() else {
        return std::future::pending().await;
    };
    hooks.next_instruction_frame().await
}

pub(crate) fn integration_host_observation() -> IntegrationHostObservation {
    let hooks = active();
    let cycle = hooks
        .as_ref()
        .map(|hooks| hooks.latest_cycle())
        .unwrap_or_default();
    IntegrationHostObservation {
        paused: INTEGRATION_RECONCILE_PAUSED.load(Ordering::SeqCst),
        gate_engaged: INTEGRATION_RECONCILE_GATE_ENGAGED.load(Ordering::SeqCst),
        control_view_attempts: hooks
            .as_ref()
            .map_or(0, |hooks| hooks.control_view_attempts()),
        control_view_completions: hooks
            .as_ref()
            .map_or(0, |hooks| hooks.control_view_completions()),
        control_connect_attempts: hooks
            .as_ref()
            .map_or(0, |hooks| hooks.control_connect_attempts()),
        control_physical_dials: hooks
            .as_ref()
            .map_or(0, |hooks| hooks.control_physical_dials()),
        reconcile_attempts: hooks.as_ref().map_or(0, |hooks| hooks.reconcile_attempts()),
        reconcile_completions: hooks
            .as_ref()
            .map_or(0, |hooks| hooks.reconcile_completions()),
        authority_channels: hooks.as_ref().map_or(0, |hooks| hooks.authority_channels()),
        cycles: cycle.cycles,
        report_attempts: cycle.report_attempts,
    }
}

pub(crate) fn install_runtime(access: HostRuntimeAccess) {
    *RUNTIME_ACCESS.lock().expect("runtime access lock") = Some(access);
}

pub(crate) fn install_lifecycle_service(service: Arc<crate::service::lifecycle::LifecycleService>) {
    *LIFECYCLE_SERVICE.lock().expect("lifecycle service lock") = Some(service);
}

pub(crate) fn lifecycle_stats() -> Option<crate::service::lifecycle::LifecycleStatsSnapshot> {
    LIFECYCLE_SERVICE
        .lock()
        .expect("lifecycle service lock")
        .as_ref()
        .map(|service| service.stats())
}

pub(crate) fn set_integration_reconcile_paused(paused: bool) {
    INTEGRATION_RECONCILE_PAUSED.store(paused, Ordering::SeqCst);
}

pub(crate) async fn integration_reconcile_gate(cancel: &tokio_util::sync::CancellationToken) {
    if !INTEGRATION_RECONCILE_PAUSED.load(Ordering::SeqCst) {
        INTEGRATION_RECONCILE_GATE_ENGAGED.store(false, Ordering::SeqCst);
        return;
    }
    INTEGRATION_RECONCILE_GATE_ENGAGED.store(true, Ordering::SeqCst);
    while INTEGRATION_RECONCILE_PAUSED.load(Ordering::SeqCst) && !cancel.is_cancelled() {
        tokio::select! {
            biased;
            () = cancel.cancelled() => break,
            () = tokio::time::sleep(Duration::from_millis(10)) => {}
        }
    }
    INTEGRATION_RECONCILE_GATE_ENGAGED.store(false, Ordering::SeqCst);
}

pub(crate) type HostRuntimeSnapshot = (
    Arc<crate::local::LocalOwner>,
    Arc<crate::local::ReaderLifecycle<quervant_objectstore::S3ObjectStore>>,
    Arc<quervant_objectstore::S3ObjectStore>,
);

pub(crate) fn take_runtime_snapshot() -> Option<HostRuntimeSnapshot> {
    let guard = RUNTIME_ACCESS.lock().expect("runtime access lock");
    guard.as_ref().map(|access| {
        (
            Arc::clone(&access.owner),
            Arc::clone(&access.reader),
            Arc::clone(&access.reader_store),
        )
    })
}

pub(crate) type HostIntegrationRuntimeSnapshot = (
    Arc<crate::local::LocalOwner>,
    Arc<crate::local::ReaderLifecycle<quervant_objectstore::S3ObjectStore>>,
    Arc<crate::local::WriterLifecycle<quervant_objectstore::S3ObjectStore>>,
    Arc<quervant_objectstore::S3ObjectStore>,
);

pub(crate) fn take_integration_runtime_snapshot() -> Option<HostIntegrationRuntimeSnapshot> {
    let guard = RUNTIME_ACCESS.lock().expect("runtime access lock");
    guard.as_ref().map(|access| {
        (
            Arc::clone(&access.owner),
            Arc::clone(&access.reader),
            Arc::clone(&access.writer),
            Arc::clone(&access.reader_store),
        )
    })
}

pub(crate) fn install(hooks: Arc<HostTestHooks>) {
    *ACTIVE.lock().expect("host test hooks lock") = Some(hooks);
}

pub(crate) fn clear() {
    *ACTIVE.lock().expect("host test hooks lock") = None;
    *RUNTIME_ACCESS.lock().expect("runtime access lock") = None;
    *LIFECYCLE_SERVICE.lock().expect("lifecycle service lock") = None;
    INTEGRATION_RECONCILE_PAUSED.store(false, Ordering::SeqCst);
    INTEGRATION_RECONCILE_GATE_ENGAGED.store(false, Ordering::SeqCst);
}

pub(crate) fn active() -> Option<Arc<HostTestHooks>> {
    ACTIVE.lock().expect("host test hooks lock").clone()
}

pub(crate) fn record_authority_channel() {
    if let Some(hooks) = active() {
        hooks.record_authority_channel();
    }
}

pub(crate) fn record_control_view_attempt() {
    if let Some(hooks) = active() {
        hooks.control_view_attempts.fetch_add(1, Ordering::SeqCst);
    }
}

pub(crate) fn record_control_view_completion() {
    if let Some(hooks) = active() {
        hooks
            .control_view_completions
            .fetch_add(1, Ordering::SeqCst);
    }
}

pub(crate) fn record_control_connect_attempt() {
    if let Some(hooks) = active() {
        hooks
            .control_connect_attempts
            .fetch_add(1, Ordering::SeqCst);
        hooks.record_capture_connect();
    }
}

pub(crate) fn record_control_physical_dial() {
    if let Some(hooks) = active() {
        hooks.control_physical_dials.fetch_add(1, Ordering::SeqCst);
        hooks.record_capture_physical_dial();
    }
}

pub(crate) async fn with_loop_attribution<F: std::future::Future>(
    kind: LoopKind,
    id: u64,
    future: F,
) -> F::Output {
    CAPTURE_ATTRIBUTION
        .scope(CaptureAttribution { kind, id }, future)
        .await
}

pub(crate) fn begin_loop_attempt(kind: LoopKind) -> u64 {
    active()
        .map(|hooks| hooks.begin_loop_attempt(kind))
        .unwrap_or(0)
}

pub(crate) fn complete_loop_attempt(kind: LoopKind, id: u64, class: LoopResultClass) {
    if let Some(hooks) = active() {
        hooks.complete_loop_attempt(kind, id, class);
    }
}

pub(crate) fn membership_result_class(
    result: &crate::control::ControlResult<crate::control::NodeTick>,
) -> LoopResultClass {
    use crate::control::NodeTick;
    match result {
        Ok(NodeTick::Registered { .. } | NodeTick::Renewed { .. }) => LoopResultClass::Success,
        Ok(NodeTick::Busy) => LoopResultClass::Busy,
        Err(error)
            if crate::host::backoff::is_fatal_control(*error)
                || !crate::host::backoff::is_recoverable_transport(*error) =>
        {
            LoopResultClass::Fatal
        }
        Err(_) => LoopResultClass::Recoverable,
    }
}

pub(crate) fn view_result_class(
    result: &crate::control::ControlResult<crate::control::ControlView>,
) -> LoopResultClass {
    match result {
        Ok(_) => LoopResultClass::Success,
        Err(error)
            if crate::host::backoff::is_fatal_control(*error)
                && !crate::host::backoff::is_recoverable_transport(*error) =>
        {
            LoopResultClass::Fatal
        }
        Err(_) => LoopResultClass::Recoverable,
    }
}

pub(crate) fn arm_capture() {
    if let Some(hooks) = active() {
        hooks.arm_capture();
    }
}

pub(crate) fn mark_restore_begin() {
    if let Some(hooks) = active() {
        let _ = hooks.mark_restore_begin();
    }
}

pub(crate) fn mark_restore_end() {
    if let Some(hooks) = active() {
        let _ = hooks.mark_restore_end();
    }
}

pub(crate) fn capture_snapshot() -> Option<HostCaptureSnapshot> {
    active().map(|hooks| hooks.capture_snapshot())
}

pub(crate) fn record_settlement(snapshot: HostSettlementSnapshot) {
    if let Some(hooks) = active() {
        hooks.record_settlement(snapshot);
    }
}

pub(crate) fn settlement_snapshot() -> Option<HostSettlementSnapshot> {
    active().and_then(|hooks| hooks.settlement_snapshot())
}

pub(crate) fn server_fault_enabled() -> bool {
    active().is_some_and(|hooks| hooks.server_fault_enabled)
}

pub(crate) async fn await_server_fault() -> ServerTaskOutcome {
    match active() {
        Some(hooks) => hooks.await_server_fault().await,
        None => std::future::pending().await,
    }
}

pub(crate) fn trigger_server_fault(outcome: ServerTaskOutcome) -> bool {
    active().is_some_and(|hooks| hooks.trigger_server_fault(outcome))
}

pub(crate) fn record_supervisor_selection(kind: SupervisorSelectionKind) {
    if let Some(hooks) = active() {
        hooks.record_supervisor_selection(kind);
    }
}

pub(crate) fn supervisor_selection() -> Option<(SupervisorSelectionKind, u64)> {
    active().and_then(|hooks| hooks.supervisor_selection())
}

pub(crate) fn record_membership_attempt() {
    if let Some(hooks) = active() {
        hooks.membership_attempts.fetch_add(1, Ordering::SeqCst);
    }
}

pub(crate) fn record_membership_completion() {
    if let Some(hooks) = active() {
        hooks.membership_completions.fetch_add(1, Ordering::SeqCst);
    }
}

pub(crate) fn record_reconcile_attempt() {
    if let Some(hooks) = active() {
        hooks.reconcile_attempts.fetch_add(1, Ordering::SeqCst);
    }
}

pub(crate) fn record_reconcile_completion() {
    if let Some(hooks) = active() {
        hooks.reconcile_completions.fetch_add(1, Ordering::SeqCst);
    }
}

pub(crate) fn r05_extra_dial_due() -> bool {
    let Some(hooks) = active() else {
        return false;
    };
    let attribution = CAPTURE_ATTRIBUTION
        .try_with(|attribution| *attribution)
        .ok();
    hooks.r05_extra_dial_due(attribution)
}

pub(crate) fn r05_skip_reconcile_wait(completed_attempt_id: u64) -> bool {
    let Some(hooks) = active() else {
        return false;
    };
    hooks.r05_skip_reconcile_wait(completed_attempt_id)
}

pub(crate) fn r05_trigger_observation() -> Option<R05TriggerObservation> {
    active().and_then(|hooks| hooks.r05_trigger_observation())
}

/// Return a configured loop completion/panic fault once its trigger file exists.
pub(crate) fn loop_fault(point: BlockPoint) -> Option<LoopFault> {
    let hooks = active()?;
    let spec = match point {
        BlockPoint::Membership => hooks.membership_fault.as_ref(),
        BlockPoint::Reconcile => hooks.reconcile_fault.as_ref(),
    }?;
    spec.0.exists().then_some(spec.1)
}

/// Test-only async pause after the first successful membership registration.
pub(crate) async fn pause_membership_after_register(cancel: &tokio_util::sync::CancellationToken) {
    let Some(path) = active().and_then(|hooks| hooks.pause_membership_after_register.clone())
    else {
        return;
    };
    loop {
        if path.exists() || cancel.is_cancelled() {
            return;
        }
        tokio::select! {
            biased;
            () = cancel.cancelled() => return,
            () = tokio::time::sleep(Duration::from_millis(10)) => {}
        }
    }
}

/// Deterministic entry acknowledgement path beside one release file.
pub(crate) fn reconcile_block_entered_path(release: &Path) -> PathBuf {
    PathBuf::from(format!("{}.entered", release.display()))
}

/// Deterministic blocking section inside an owned async task poll.
///
/// It intentionally blocks the worker thread without yielding, so Tokio task
/// abort cannot interrupt the section until the release file exists. The
/// host's bounded abort-join budget therefore observes a genuinely
/// non-joining owned task.
pub(crate) fn block_if_configured(point: BlockPoint) {
    let Some(hooks) = active() else {
        return;
    };
    let Some(path) = hooks.block_file(point).map(std::path::Path::to_path_buf) else {
        return;
    };
    if point == BlockPoint::Reconcile {
        let _ = std::fs::write(reconcile_block_entered_path(&path), b"entered");
    }
    while !path.exists() {
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// One absolute real-clock deadline that also works while Tokio virtual time
/// is paused. Dropping it cancels its watchdog thread.
pub(crate) struct RealDeadline {
    expired: tokio::sync::oneshot::Receiver<()>,
    cancel: Option<std::sync::mpsc::Sender<()>>,
}

impl RealDeadline {
    pub(crate) fn new(limit: Duration) -> Self {
        let deadline = std::time::Instant::now() + limit;
        let (expired_tx, expired) = tokio::sync::oneshot::channel();
        let (cancel_tx, cancel_rx) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if cancel_rx.recv_timeout(remaining).is_err() {
                let _ = expired_tx.send(());
            }
        });
        Self {
            expired,
            cancel: Some(cancel_tx),
        }
    }

    pub(crate) async fn expired(&mut self) {
        let _ = (&mut self.expired).await;
    }
}

impl Drop for RealDeadline {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(());
        }
    }
}

/// One bounded reader-slot probe result witness for the fresh R04
/// Coordinator process. It records exactly the first forwarded result for the
/// configured old reader assignment after the real probe future resolves.
struct ReaderProbeWitnessState {
    frame: Option<String>,
    probes: u64,
    last_assignment: Option<crate::control::Assignment>,
    last_result: Option<&'static str>,
}

pub(crate) struct ReaderProbeWitness {
    expected: crate::control::Assignment,
    native: u64,
    state: Mutex<ReaderProbeWitnessState>,
    notify: Notify,
}

impl ReaderProbeWitness {
    pub(crate) fn new(expected: crate::control::Assignment, native: u64) -> Arc<Self> {
        Arc::new(Self {
            expected,
            native,
            state: Mutex::new(ReaderProbeWitnessState {
                frame: None,
                probes: 0,
                last_assignment: None,
                last_result: None,
            }),
            notify: Notify::new(),
        })
    }

    fn probe_result_token(result: &crate::control::placement::SlotProbeResult) -> &'static str {
        use crate::control::placement::SlotProbeResult;
        match result {
            SlotProbeResult::Empty(_) => "EMPTY",
            SlotProbeResult::Ready(_) => "READY",
            SlotProbeResult::Released { .. } => "RELEASED",
            SlotProbeResult::Unavailable => "UNAVAILABLE",
        }
    }

    fn observe(
        &self,
        request: &crate::control::placement::SlotProbeRequest,
        result: &crate::control::placement::SlotProbeResult,
    ) {
        let token = Self::probe_result_token(result);
        let mut state = self.state.lock().expect("reader probe witness lock");
        state.probes = state.probes.saturating_add(1);
        state.last_assignment = Some(request.assignment);
        state.last_result = Some(token);
        let exact = request.cluster == self.expected.shard().cluster()
            && request.native == self.native
            && request.assignment == self.expected;
        if exact && state.frame.is_none() {
            let operation = request.operation.map_or_else(
                || "0".to_owned(),
                |operation| operation.generation().to_string(),
            );
            let assignment = request.assignment;
            state.frame = Some(format!(
                "QVPROBE\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                request.cluster,
                request.native,
                assignment.shard().index().get(),
                assignment.shard().shard(),
                assignment.node_id().get(),
                assignment.incarnation().get(),
                assignment.assignment_revision().get(),
                operation,
                token,
            ));
        }
        drop(state);
        self.notify.notify_waiters();
    }

    pub(crate) async fn wait_frame(&self, limit: Duration) -> Result<String, String> {
        let mut deadline = RealDeadline::new(limit);
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let state = self.state.lock().expect("reader probe witness lock");
                if let Some(frame) = &state.frame {
                    return Ok(frame.clone());
                }
            }
            tokio::select! {
                () = notified => {}
                () = deadline.expired() => {
                    let state = self.state.lock().expect("reader probe witness lock");
                    return Err(format!(
                        "reader probe witness timed out after {limit:?}: operation=reader_probe_witness expected={:?} probes={} emitted={} last_assignment={:?} last_result={:?}",
                        self.expected,
                        state.probes,
                        state.frame.is_some(),
                        state.last_assignment,
                        state.last_result,
                    ));
                }
            }
        }
    }
}

struct WitnessedReaderSlotProbe {
    inner: Arc<dyn crate::control::placement::ReaderSlotProbe>,
    witness: Arc<ReaderProbeWitness>,
}

impl crate::control::placement::ReaderSlotProbe for WitnessedReaderSlotProbe {
    fn probe<'a>(
        &'a self,
        request: &'a crate::control::placement::SlotProbeRequest,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = crate::control::placement::SlotProbeResult>
                + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            let result = self.inner.probe(request).await;
            self.witness.observe(request, &result);
            result
        })
    }
}

pub(crate) fn wrap_witnessed_reader_slot_probe(
    inner: Arc<dyn crate::control::placement::ReaderSlotProbe>,
    witness: Arc<ReaderProbeWitness>,
) -> Arc<dyn crate::control::placement::ReaderSlotProbe> {
    Arc::new(WitnessedReaderSlotProbe { inner, witness })
}

pub(crate) fn wrap_reader_slot_probe(
    inner: Arc<dyn crate::control::placement::ReaderSlotProbe>,
) -> Arc<dyn crate::control::placement::ReaderSlotProbe> {
    match active().and_then(|hooks| hooks.reader_probe_witness()) {
        Some(witness) => wrap_witnessed_reader_slot_probe(inner, witness),
        None => inner,
    }
}

struct InstructionScheduleState {
    events: Mutex<VecDeque<(tokio::time::Instant, Duration)>>,
    notify: Notify,
}

thread_local! {
    static INSTRUCTION_SCHEDULE_WITNESS: RefCell<Option<Arc<InstructionScheduleState>>> =
        const { RefCell::new(None) };
}

pub(crate) struct InstructionScheduleWitnessGuard;

impl Drop for InstructionScheduleWitnessGuard {
    fn drop(&mut self) {
        INSTRUCTION_SCHEDULE_WITNESS.with(|cell| {
            *cell.borrow_mut() = None;
        });
    }
}

pub(crate) fn arm_instruction_schedule_witness() -> InstructionScheduleWitnessGuard {
    INSTRUCTION_SCHEDULE_WITNESS.with(|cell| {
        *cell.borrow_mut() = Some(Arc::new(InstructionScheduleState {
            events: Mutex::new(VecDeque::new()),
            notify: Notify::new(),
        }));
    });
    InstructionScheduleWitnessGuard
}

pub(crate) fn record_instruction_retry_schedule(delay: Duration) {
    let state = INSTRUCTION_SCHEDULE_WITNESS.with(|cell| cell.borrow().as_ref().map(Arc::clone));
    if let Some(state) = state {
        state
            .events
            .lock()
            .expect("instruction schedule lock")
            .push_back((tokio::time::Instant::now(), delay));
        state.notify.notify_waiters();
    }
}

pub(crate) async fn wait_instruction_retry_schedule(
    count: usize,
    limit: Duration,
) -> Result<(tokio::time::Instant, Duration), String> {
    let state = INSTRUCTION_SCHEDULE_WITNESS
        .with(|cell| cell.borrow().as_ref().map(Arc::clone))
        .ok_or_else(|| "instruction schedule witness is not armed".to_owned())?;
    let mut deadline = RealDeadline::new(limit);
    loop {
        let notified = state.notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        {
            let events = state.events.lock().expect("instruction schedule lock");
            if count > 0
                && let Some((at, delay)) = events.get(count - 1).copied()
            {
                return Ok((at, delay));
            }
        }
        tokio::select! {
            () = notified => {}
            () = deadline.expired() => {
                let events = state.events.lock().expect("instruction schedule lock");
                return Err(format!(
                    "wait_instruction_retry_schedule timed out after {limit:?}: operation=instruction_retry_schedule expected_count={count} observed={} events={:?}",
                    events.len(),
                    events.iter().copied().collect::<Vec<_>>(),
                ));
            }
        }
    }
}

/// Result of one test-only stage gate wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StageGateError {
    SenderLost,
    Expired,
}

/// Acknowledge exact stage arrival and permit continuation only after one
/// explicit successful release. Sender loss and expiry never permit fallthrough.
pub(crate) async fn await_stage_release(
    arrived: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
    expiry: Duration,
) -> Result<(), StageGateError> {
    await_stage_release_with_expiry_trigger(arrived, release, expiry, None).await
}

/// Stage gate with an optional test-only expiry trigger. The trigger still
/// enters the real timeout branch against the still-pending release receiver.
pub(crate) async fn await_stage_release_with_expiry_trigger(
    arrived: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
    expiry: Duration,
    expiry_trigger: Option<tokio::sync::oneshot::Receiver<()>>,
) -> Result<(), StageGateError> {
    let _ = arrived.send(());
    await_stage_release_after_signal(release, expiry, expiry_trigger).await
}

/// Wait on the same real release/expiry controls while retaining an unsent
/// arrival sender, so an arrival consumer remains pending until the gate itself
/// resolves or is dropped.
pub(crate) async fn await_stage_release_withheld_arrival(
    arrived: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
    expiry: Duration,
    expiry_trigger: Option<tokio::sync::oneshot::Receiver<()>>,
) -> Result<(), StageGateError> {
    let retained_arrival_sender = arrived;
    let result = await_stage_release_after_signal(release, expiry, expiry_trigger).await;
    drop(retained_arrival_sender);
    result
}

async fn await_stage_release_after_signal(
    mut release: tokio::sync::oneshot::Receiver<()>,
    expiry: Duration,
    expiry_trigger: Option<tokio::sync::oneshot::Receiver<()>>,
) -> Result<(), StageGateError> {
    let Some(mut trigger) = expiry_trigger else {
        return match tokio::time::timeout(expiry, &mut release).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => Err(StageGateError::SenderLost),
            Err(_) => Err(StageGateError::Expired),
        };
    };
    let timeout = tokio::time::sleep(expiry);
    tokio::pin!(timeout);
    tokio::select! {
        biased;
        result = &mut release => match result {
            Ok(()) => Ok(()),
            Err(_) => Err(StageGateError::SenderLost),
        },
        _ = &mut timeout => Err(StageGateError::Expired),
        _ = &mut trigger => {
            match tokio::time::timeout(Duration::ZERO, &mut release).await {
                Ok(Ok(())) => Ok(()),
                Ok(Err(_)) => Err(StageGateError::SenderLost),
                Err(_) => Err(StageGateError::Expired),
            }
        }
    }
}

/// Current monotonic quarantine observation sequence.
pub(crate) fn quarantine_observation_sequence() -> u64 {
    QUARANTINE_OBSERVATIONS
        .lock()
        .expect("quarantine observation lock")
        .next_sequence
}

/// Record one test-only quarantine ownership decision. The global bounded log
/// serves in-process controls, while configured host children also emit one
/// sanitized frame on stdout for a cross-process waiter.
pub(crate) fn record_quarantine_decision(decision: QuarantineDecision) {
    let (sequence, emit) = {
        let mut log = QUARANTINE_OBSERVATIONS
            .lock()
            .expect("quarantine observation lock");
        log.next_sequence = log.next_sequence.saturating_add(1);
        let sequence = log.next_sequence;
        log.events.push_back((sequence, decision));
        while log.events.len() > 64 {
            log.events.pop_front();
        }
        let emit = active().is_some_and(|hooks| hooks.emit_quarantine_frames);
        (sequence, emit)
    };
    QUARANTINE_NOTIFY.notify_waiters();
    if emit {
        use std::io::Write;
        let mut stdout = std::io::stdout().lock();
        let _ = writeln!(stdout, "QVQUAR\t{}\t{sequence}", decision.tag());
        let _ = stdout.flush();
    }
}

/// Wait for one exact quarantine decision after `after`, registering the
/// notification before rechecking the bounded observation log. The wait is
/// bounded by one absolute real-clock deadline and reports the last sequence
/// and retained decisions on expiry.
pub(crate) async fn wait_quarantine_decision(
    after: u64,
    expected: QuarantineDecision,
    limit: Duration,
) -> Result<u64, String> {
    let mut deadline = RealDeadline::new(limit);
    loop {
        let notified = QUARANTINE_NOTIFY.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        {
            let log = QUARANTINE_OBSERVATIONS
                .lock()
                .expect("quarantine observation lock");
            if let Some((sequence, _)) = log
                .events
                .iter()
                .find(|(sequence, decision)| *sequence > after && *decision == expected)
            {
                return Ok(*sequence);
            }
        }
        tokio::select! {
            () = notified => {}
            () = deadline.expired() => {
                let log = QUARANTINE_OBSERVATIONS
                    .lock()
                    .expect("quarantine observation lock");
                let decisions: Vec<(u64, &'static str)> = log
                    .events
                    .iter()
                    .map(|(sequence, decision)| (*sequence, decision.tag()))
                    .collect();
                return Err(format!(
                    "wait_quarantine_decision timed out after {limit:?}: operation=quarantine_decision after={after} expected={} last_sequence={} decisions={decisions:?}",
                    expected.tag(),
                    log.next_sequence,
                ));
            }
        }
    }
}

/// Emit one exact assignment reconciliation observation for a configured
/// cross-process host child.
pub(crate) fn record_assignment_reconcile(
    role: &'static str,
    assignment: crate::control::Assignment,
    outcome: &'static str,
) {
    let Some(hooks) = active() else {
        return;
    };
    if !hooks.emit_assignment_frames {
        return;
    }
    use std::io::Write;
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(
        stdout,
        "QVASSIGN\t{role}\t{}\t{}\t{}\t{}\t{}\t{outcome}",
        assignment.shard().index().get(),
        assignment.shard().shard(),
        assignment.node_id().get(),
        assignment.incarnation().get(),
        assignment.assignment_revision().get(),
    );
    let _ = stdout.flush();
}

#[cfg(test)]
mod capture_tests {
    use super::*;

    async fn record_attributed_io(
        hooks: &HostTestHooks,
        kind: LoopKind,
        id: u64,
        connects: usize,
        physical_dials: usize,
    ) {
        CAPTURE_ATTRIBUTION
            .scope(CaptureAttribution { kind, id }, async {
                for _ in 0..connects {
                    hooks.record_capture_connect();
                }
                for _ in 0..physical_dials {
                    hooks.record_capture_physical_dial();
                }
            })
            .await;
    }

    async fn record_attempt(
        hooks: &HostTestHooks,
        kind: LoopKind,
        class: LoopResultClass,
        connects: usize,
        physical_dials: usize,
    ) {
        let id = hooks.begin_loop_attempt(kind);
        record_attributed_io(hooks, kind, id, connects, physical_dials).await;
        hooks.complete_loop_attempt(kind, id, class);
    }

    async fn spanning_phase_snapshot(
        complete_trigger_before_restore: bool,
        extra_trigger_dial: bool,
    ) -> (HostCaptureSnapshot, u64) {
        let hooks = HostTestHooks::new(None, None);
        hooks.arm_capture();
        record_attempt(
            &hooks,
            LoopKind::Membership,
            LoopResultClass::Recoverable,
            1,
            1,
        )
        .await;
        record_attempt(&hooks, LoopKind::View, LoopResultClass::Recoverable, 1, 1).await;
        tokio::time::advance(Duration::from_secs(1)).await;
        record_attempt(
            &hooks,
            LoopKind::Membership,
            LoopResultClass::Recoverable,
            1,
            1,
        )
        .await;
        record_attempt(&hooks, LoopKind::View, LoopResultClass::Recoverable, 1, 1).await;
        tokio::time::advance(Duration::from_secs(2)).await;
        let trigger_id = hooks.begin_loop_attempt(LoopKind::View);
        record_attributed_io(
            &hooks,
            LoopKind::View,
            trigger_id,
            1,
            if extra_trigger_dial { 2 } else { 1 },
        )
        .await;
        if complete_trigger_before_restore {
            hooks.complete_loop_attempt(LoopKind::View, trigger_id, LoopResultClass::Success);
        }
        tokio::time::advance(Duration::from_millis(100)).await;
        let _ = hooks.mark_restore_begin();
        tokio::time::advance(Duration::from_millis(100)).await;
        let _ = hooks.mark_restore_end();
        if !complete_trigger_before_restore {
            hooks.complete_loop_attempt(LoopKind::View, trigger_id, LoopResultClass::Success);
        }
        tokio::time::advance(Duration::from_millis(500)).await;
        record_attempt(&hooks, LoopKind::View, LoopResultClass::Success, 1, 1).await;
        tokio::time::advance(Duration::from_secs(2)).await;
        record_attempt(&hooks, LoopKind::Membership, LoopResultClass::Success, 1, 1).await;
        (hooks.capture_snapshot(), trigger_id)
    }

    async fn phase_snapshot(
        extra_view_connect: bool,
        extra_view_dial: bool,
        remove_view_retry_delay: bool,
    ) -> HostCaptureSnapshot {
        let hooks = HostTestHooks::new(None, None);
        hooks.arm_capture();
        record_attempt(
            &hooks,
            LoopKind::Membership,
            LoopResultClass::Recoverable,
            1,
            1,
        )
        .await;
        record_attempt(
            &hooks,
            LoopKind::View,
            LoopResultClass::Recoverable,
            if extra_view_connect { 2 } else { 1 },
            if extra_view_dial { 2 } else { 1 },
        )
        .await;
        if remove_view_retry_delay {
            // Negative control: the view retries immediately instead of
            // observing its required one-second recoverable delay.
            record_attempt(&hooks, LoopKind::View, LoopResultClass::Recoverable, 1, 1).await;
            tokio::time::advance(Duration::from_secs(1)).await;
            record_attempt(
                &hooks,
                LoopKind::Membership,
                LoopResultClass::Recoverable,
                1,
                1,
            )
            .await;
        } else {
            tokio::time::advance(Duration::from_secs(1)).await;
            record_attempt(
                &hooks,
                LoopKind::Membership,
                LoopResultClass::Recoverable,
                1,
                1,
            )
            .await;
            record_attempt(&hooks, LoopKind::View, LoopResultClass::Recoverable, 1, 1).await;
        }
        tokio::time::advance(Duration::from_millis(100)).await;
        let _ = hooks.mark_restore_begin();
        tokio::time::advance(Duration::from_millis(100)).await;
        let _ = hooks.mark_restore_end();
        tokio::time::advance(Duration::from_secs(2)).await;
        record_attempt(&hooks, LoopKind::Membership, LoopResultClass::Success, 1, 1).await;
        record_attempt(&hooks, LoopKind::View, LoopResultClass::Success, 1, 1).await;
        hooks.capture_snapshot()
    }

    #[tokio::test(start_paused = true)]
    async fn capture_phase_positive_and_negative_sensitivity_controls() {
        let positive = phase_snapshot(false, false, false).await;
        let frames = positive.to_frames();
        let parsed = HostCaptureSnapshot::parse_frames(&frames[0], &frames[1..])
            .expect("capture frame round trip");
        assert_eq!(parsed, positive);
        assert_eq!(positive.validate_phase(), Ok(()));
        assert_eq!(positive.factory_connects, 6);
        assert_eq!(positive.other_connects, 0);
        assert_eq!(positive.physical_dials, 6);
        assert_eq!(positive.other_physical_dials, 0);

        let extra = phase_snapshot(true, false, false).await;
        assert_eq!(
            extra.validate_phase(),
            Err(CaptureCheckError::ConnectCount {
                kind: LoopKind::View,
                id: 1,
                connects: 2,
            }),
            "one extra connect inside the tagged view must fail the count oracle"
        );

        let extra_dial = phase_snapshot(false, true, false).await;
        assert_eq!(
            extra_dial.validate_phase(),
            Err(CaptureCheckError::PhysicalDialCount {
                kind: LoopKind::View,
                id: 1,
                physical_dials: 2,
            }),
            "one extra physical endpoint dial inside the tagged view must fail the dial oracle"
        );

        let missing_delay = phase_snapshot(false, false, true).await;
        assert_eq!(
            missing_delay.validate_phase(),
            Err(CaptureCheckError::DelayTooShort {
                kind: LoopKind::View,
                id: 2,
                required_us: 1_000_000,
                actual_us: 0,
            }),
            "removing the recoverable retry delay must fail the spacing oracle"
        );

        // A physical dial attributed to no active attempt must break the exact
        // aggregate attribution even when every per-attempt bound holds.
        let mut unattributed = phase_snapshot(false, false, false).await;
        unattributed.physical_dials = unattributed.physical_dials.saturating_add(1);
        assert_eq!(
            unattributed.validate_phase(),
            Err(CaptureCheckError::PhysicalDialReconciliation {
                tagged: 6,
                other: 0,
                total: 7,
            })
        );
    }

    #[tokio::test(start_paused = true)]
    async fn capture_phase_accepts_spanning_success_and_keeps_outage_controls() {
        let (spanning, trigger_id) = spanning_phase_snapshot(false, false).await;
        assert_eq!(spanning.validate_phase(), Ok(()));

        let (completed_before, before_id) = spanning_phase_snapshot(true, false).await;
        assert_eq!(
            completed_before.validate_phase(),
            Err(CaptureCheckError::UnexpectedSuccessDuringOutage {
                kind: LoopKind::View,
                id: before_id,
            }),
            "a success completed at/before restore begin remains an outage success"
        );

        let (extra_dial, extra_id) = spanning_phase_snapshot(false, true).await;
        assert_eq!(
            extra_dial.validate_phase(),
            Err(CaptureCheckError::PhysicalDialCount {
                kind: LoopKind::View,
                id: extra_id,
                physical_dials: 2,
            }),
            "the extra dial remains attributed to the spanning trigger attempt"
        );
        let mut repaired = extra_dial.clone();
        let trigger = repaired
            .view
            .attempts
            .iter_mut()
            .find(|attempt| attempt.id == extra_id)
            .expect("trigger attempt");
        trigger.physical_dials = 1;
        repaired.physical_dials = repaired.physical_dials.saturating_sub(1);
        assert_eq!(
            repaired.validate_phase(),
            Ok(()),
            "removing only the injected extra dial restores the phase oracle"
        );

        let mut pending = spanning.clone();
        let trigger = pending
            .view
            .attempts
            .iter_mut()
            .find(|attempt| attempt.id == trigger_id)
            .expect("trigger attempt");
        trigger.class = LoopResultClass::Pending;
        trigger.completed_us = None;
        assert_eq!(
            pending.validate_phase(),
            Err(CaptureCheckError::UnexpectedSuccessDuringOutage {
                kind: LoopKind::View,
                id: trigger_id,
            }),
            "an unresolved pending attempt started during the outage remains rejected"
        );
    }

    #[tokio::test]
    async fn r05_control_modes_arm_only_after_completed_failure_and_retry() {
        let extra = HostTestHooks::new(None, None).with_r05_control(R05ControlMode::ExtraDial);
        let first = extra.begin_loop_attempt(LoopKind::View);
        extra.complete_loop_attempt(LoopKind::View, first, LoopResultClass::Recoverable);
        assert!(
            !extra.r05_extra_dial_due(Some(CaptureAttribution {
                kind: LoopKind::View,
                id: first,
            })),
            "one completed failure before any retry must not arm the control"
        );
        let retry = extra.begin_loop_attempt(LoopKind::View);
        extra.complete_loop_attempt(LoopKind::View, retry, LoopResultClass::Recoverable);
        let trigger = extra.begin_loop_attempt(LoopKind::View);
        assert!(
            !extra.r05_extra_dial_due(Some(CaptureAttribution {
                kind: LoopKind::Membership,
                id: trigger,
            })),
            "a membership connect must not consume the view retry trigger"
        );
        assert!(extra.r05_extra_dial_due(Some(CaptureAttribution {
            kind: LoopKind::View,
            id: trigger,
        })));
        let observation = extra.r05_trigger_observation().expect("recorded trigger");
        assert_eq!(observation.mode, R05ControlMode::ExtraDial);
        assert_eq!(observation.first_failure_id, first);
        assert_eq!(observation.retry_id, retry);
        assert_eq!(observation.trigger_attempt_id, trigger);
        assert_eq!(
            observation.to_frame(),
            format!("QVTRIG\tEXTRA_DIAL\t{first}\t{retry}\t{trigger}")
        );
        assert!(
            !extra.r05_extra_dial_due(Some(CaptureAttribution {
                kind: LoopKind::View,
                id: trigger + 1,
            })),
            "the control is one-shot"
        );
        assert!(
            !extra.r05_skip_reconcile_wait(retry),
            "modes are isolated from each other"
        );

        let skip =
            HostTestHooks::new(None, None).with_r05_control(R05ControlMode::SkipReconcileWait);
        let first = skip.begin_loop_attempt(LoopKind::View);
        skip.complete_loop_attempt(LoopKind::View, first, LoopResultClass::Recoverable);
        assert!(!skip.r05_skip_reconcile_wait(first));
        let retry = skip.begin_loop_attempt(LoopKind::View);
        skip.complete_loop_attempt(LoopKind::View, retry, LoopResultClass::Recoverable);
        assert!(!skip.r05_extra_dial_due(Some(CaptureAttribution {
            kind: LoopKind::View,
            id: retry + 1,
        })));
        assert!(skip.r05_skip_reconcile_wait(retry));
        assert!(!skip.r05_skip_reconcile_wait(retry), "one-shot wait skip");
        let observation = skip.r05_trigger_observation().expect("recorded skip");
        assert_eq!(observation.mode, R05ControlMode::SkipReconcileWait);
        assert_eq!(observation.first_failure_id, first);
        assert_eq!(observation.retry_id, retry);
        assert_eq!(observation.trigger_attempt_id, retry);
        assert_eq!(
            observation.to_frame(),
            format!("QVTRIG\tSKIP_WAIT\t{first}\t{retry}\t{retry}")
        );
    }
}

#[cfg(test)]
mod stage_gate_tests {
    use super::*;

    #[tokio::test]
    async fn stage_gate_accepts_only_explicit_successful_release() {
        let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let waiter = tokio::spawn(await_stage_release(
            arrived_tx,
            release_rx,
            Duration::from_secs(10),
        ));
        arrived_rx.await.expect("arrival");
        release_tx.send(()).expect("release");
        assert_eq!(waiter.await.unwrap(), Ok(()));

        let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let waiter = tokio::spawn(await_stage_release(
            arrived_tx,
            release_rx,
            Duration::from_secs(10),
        ));
        arrived_rx.await.expect("arrival");
        drop(release_tx);
        assert_eq!(
            waiter.await.unwrap(),
            Err(StageGateError::SenderLost),
            "lost release sender cannot permit continuation"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn stage_gate_expiry_is_typed_and_never_permits_continuation() {
        let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
        let (_release_tx, release_rx) = tokio::sync::oneshot::channel();
        let waiter = tokio::spawn(await_stage_release(
            arrived_tx,
            release_rx,
            Duration::from_secs(10),
        ));
        arrived_rx.await.expect("arrival");
        tokio::time::advance(Duration::from_millis(9_999)).await;
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished(), "no expiry before the deadline");
        tokio::time::advance(Duration::from_millis(1)).await;
        assert_eq!(waiter.await.unwrap(), Err(StageGateError::Expired));
    }

    #[tokio::test]
    async fn stage_gate_trigger_expires_pending_receiver_without_sender_loss() {
        let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let (trigger_tx, trigger_rx) = tokio::sync::oneshot::channel();
        let waiter = tokio::spawn(await_stage_release_with_expiry_trigger(
            arrived_tx,
            release_rx,
            Duration::from_secs(30),
            Some(trigger_rx),
        ));
        arrived_rx.await.expect("arrival");
        tokio::task::yield_now().await;
        assert!(
            !waiter.is_finished(),
            "no expiry before the explicit trigger"
        );
        trigger_tx.send(()).expect("expiry trigger");
        assert_eq!(waiter.await.unwrap(), Err(StageGateError::Expired));
        drop(release_tx);
    }
}

#[cfg(test)]
mod synchronized_wait_tests {
    use super::*;
    use crate::catalog::{ClusterId, IndexId, RoutingTopology};
    use crate::control::placement::{ReaderSlotProbe, SlotProbeRequest, SlotProbeResult};
    use crate::control::{Assignment, AssignmentRevision, AssignmentRole, Incarnation, NodeId};

    fn witness_assignment(revision: u64) -> Assignment {
        let shard = RoutingTopology::new(2)
            .unwrap()
            .shard(
                ClusterId::from_bytes([0x21; 16]).unwrap(),
                IndexId::new(1).unwrap(),
                0,
            )
            .unwrap();
        Assignment::new(
            shard,
            AssignmentRole::Reader,
            NodeId::new(1).unwrap(),
            Incarnation::new(1).unwrap(),
            AssignmentRevision::new(revision).unwrap(),
        )
        .unwrap()
    }

    struct PendingProbe {
        result: Mutex<Option<tokio::sync::oneshot::Receiver<SlotProbeResult>>>,
    }

    impl ReaderSlotProbe for PendingProbe {
        fn probe<'a>(
            &'a self,
            _request: &'a SlotProbeRequest,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = SlotProbeResult> + Send + 'a>>
        {
            Box::pin(async move {
                let result = self
                    .result
                    .lock()
                    .expect("pending probe lock")
                    .take()
                    .expect("one pending probe");
                result.await.expect("probe result sender")
            })
        }
    }

    struct ImmediateProbe(SlotProbeResult);

    impl ReaderSlotProbe for ImmediateProbe {
        fn probe<'a>(
            &'a self,
            _request: &'a SlotProbeRequest,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = SlotProbeResult> + Send + 'a>>
        {
            let result = self.0.clone();
            Box::pin(async move { result })
        }
    }

    #[tokio::test]
    async fn quarantine_wait_withheld_decision_reports_last_sequence_and_log() {
        let error = wait_quarantine_decision(
            u64::MAX,
            QuarantineDecision::Retained,
            Duration::from_millis(50),
        )
        .await
        .unwrap_err();
        assert!(
            error.contains("wait_quarantine_decision")
                && error.contains("operation=quarantine_decision")
                && error.contains("after=18446744073709551615")
                && error.contains("expected=RETAINED")
                && error.contains("last_sequence=")
                && error.contains("decisions="),
            "{error}"
        );
    }

    #[tokio::test]
    async fn reader_probe_witness_withholds_until_resolution_and_surfaces_wrong_result() {
        let expected = witness_assignment(3);
        let witness = ReaderProbeWitness::new(expected, 42);
        let request = SlotProbeRequest::new(42, expected, None).unwrap();
        let (result_tx, result_rx) = tokio::sync::oneshot::channel();
        let inner = Arc::new(PendingProbe {
            result: Mutex::new(Some(result_rx)),
        });
        let wrapped = wrap_witnessed_reader_slot_probe(inner, Arc::clone(&witness));
        let task = tokio::spawn(async move { wrapped.probe(&request).await });

        let error = witness
            .wait_frame(Duration::from_millis(50))
            .await
            .unwrap_err();
        assert!(
            error.contains("reader probe witness")
                && error.contains("operation=reader_probe_witness")
                && error.contains("probes=0")
                && error.contains("emitted=false")
                && error.contains("last_result=None"),
            "{error}"
        );

        result_tx
            .send(SlotProbeResult::Released {
                assignment: expected,
            })
            .expect("resolve pending probe");
        let returned = task.await.expect("wrapped probe join");
        assert_eq!(
            returned,
            SlotProbeResult::Released {
                assignment: expected
            },
            "the witness returns the forwarded result unaltered"
        );
        let frame = witness
            .wait_frame(Duration::from_secs(1))
            .await
            .expect("resolved probe frame");
        let fields: Vec<&str> = frame.split('\t').collect();
        assert_eq!(fields.len(), 10, "{frame}");
        assert_eq!(fields[0], "QVPROBE");
        assert_eq!(fields[1], "21212121212121212121212121212121");
        assert_eq!(fields[2], "42");
        assert_eq!(fields[3], "1");
        assert_eq!(fields[4], "0");
        assert_eq!(fields[5], "1");
        assert_eq!(fields[6], "1");
        assert_eq!(fields[7], "3");
        assert_eq!(fields[8], "0");
        assert_eq!(fields[9], "RELEASED");
        assert_ne!(
            fields[9], "UNAVAILABLE",
            "a wrong result is surfaced rather than hidden"
        );

        // Positive control: exact assignment Unavailable emits its exact frame
        // once and remains bounded on later probes.
        let positive_witness = ReaderProbeWitness::new(expected, 42);
        let wrapped = wrap_witnessed_reader_slot_probe(
            Arc::new(ImmediateProbe(SlotProbeResult::Unavailable)),
            Arc::clone(&positive_witness),
        );
        let first = wrapped.probe(&request).await;
        assert_eq!(first, SlotProbeResult::Unavailable);
        let frame = positive_witness
            .wait_frame(Duration::from_secs(1))
            .await
            .expect("unavailable frame");
        assert!(frame.ends_with("\tUNAVAILABLE"), "{frame}");
        let _ = wrapped.probe(&request).await;
        let repeated = positive_witness
            .wait_frame(Duration::from_secs(1))
            .await
            .expect("bounded one-shot frame remains");
        assert_eq!(repeated, frame);
    }
}
