//! Private in-crate test observer hooks for D05-G2 host acceptance.
//!
//! Compiled only into the `cfg(test)` lib build. The hooks are never part of
//! production RPC, telemetry or configuration. They expose one bounded latest
//! cycle snapshot (a watch channel, not an event queue) and deterministic
//! blocking fronts for shutdown/abort regression cases.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{Notify, watch};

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
    pub(crate) membership_attempts: u64,
    pub(crate) membership_completions: u64,
    pub(crate) reconcile_attempts: u64,
    pub(crate) reconcile_completions: u64,
}

impl HostCycleSnapshot {
    /// Render one fixed, bounded, tab-separated test frame line.
    pub(crate) fn to_frame(self) -> String {
        format!(
            "QVCYCLE\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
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
            self.membership_attempts,
            self.membership_completions,
            self.reconcile_attempts,
            self.reconcile_completions,
        )
    }

    /// Parse one fixed test frame line; any malformed frame is `None`.
    pub(crate) fn parse_frame(line: &str) -> Option<Self> {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() != 30 || parts[0] != "QVCYCLE" {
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
            membership_attempts: number(26)?,
            membership_completions: number(27)?,
            reconcile_attempts: number(28)?,
            reconcile_completions: number(29)?,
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
    ConnectReconciliation {
        tagged: u64,
        other: u64,
        factory: u64,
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
            Self::ConnectReconciliation {
                tagged,
                other,
                factory,
            } => write!(
                f,
                "connect reconciliation failed: tagged {tagged} + other {other} != factory {factory}"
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
            "QVCAP\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            flag(self.armed),
            flag(self.overflow),
            self.other_connects,
            self.factory_connects,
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
                    "QVATT\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                    kind.frame_tag(),
                    attempt.id,
                    attempt.started_us,
                    timestamp(attempt.completed_us),
                    attempt.class.frame_tag(),
                    attempt.connects,
                    flag(attempt.pre_armed),
                ));
            }
        }
        lines
    }

    /// Parse one fixed-format capture header and its bounded attempt lines.
    pub(crate) fn parse_frames(header: &str, attempt_lines: &[String]) -> Option<Self> {
        let parts: Vec<&str> = header.split('\t').collect();
        if parts.len() != 21 || parts[0] != "QVCAP" {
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
            in_flight: number(8)?,
            peak_in_flight: number(7)?,
            overflow: flag(9)?,
        };
        let mut view = LoopCaptureSnapshot {
            attempts: Vec::new(),
            in_flight: number(11)?,
            peak_in_flight: number(10)?,
            overflow: flag(12)?,
        };
        for line in attempt_lines {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() != 8 || parts[0] != "QVATT" {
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
                pre_armed: match parts[7] {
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
            restore_begin_us: timestamp(5)?,
            restore_end_us: timestamp(6)?,
            membership,
            view,
            authority_channels: number(13)?,
            control_view_attempts: number(14)?,
            control_view_completions: number(15)?,
            control_connect_attempts: number(16)?,
            membership_attempts: number(17)?,
            membership_completions: number(18)?,
            reconcile_attempts: number(19)?,
            reconcile_completions: number(20)?,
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
                if attempt.connects > 1 {
                    return Err(CaptureCheckError::ConnectCount {
                        kind,
                        id: attempt.id,
                        connects: attempt.connects,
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
            if attempt.started_us < restore_begin
                && index > first_failure_index
                && matches!(
                    attempt.class,
                    LoopResultClass::Success | LoopResultClass::Pending
                )
            {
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
    restore_begin_us: Option<u64>,
    restore_end_us: Option<u64>,
    loops: [CaptureLoopState; 2],
    other_connects: u64,
    factory_connects: u64,
}

impl HostCaptureState {
    fn new() -> Self {
        Self {
            armed: false,
            restore_begin_us: None,
            restore_end_us: None,
            loops: [CaptureLoopState::new(), CaptureLoopState::new()],
            other_connects: 0,
            factory_connects: 0,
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
    membership_attempts: AtomicU64,
    membership_completions: AtomicU64,
    reconcile_attempts: AtomicU64,
    reconcile_completions: AtomicU64,
    epoch: tokio::time::Instant,
    capture: Mutex<HostCaptureState>,
    settlement: Mutex<Option<HostSettlementSnapshot>>,
    server_fault_enabled: bool,
    server_trigger: Mutex<Option<ServerTaskOutcome>>,
    server_notify: Notify,
    supervisor_selection: Mutex<Option<(SupervisorSelectionKind, u64)>>,
}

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
            membership_attempts: AtomicU64::new(0),
            membership_completions: AtomicU64::new(0),
            reconcile_attempts: AtomicU64::new(0),
            reconcile_completions: AtomicU64::new(0),
            epoch: tokio::time::Instant::now(),
            capture: Mutex::new(HostCaptureState::new()),
            settlement: Mutex::new(None),
            server_fault_enabled: false,
            server_trigger: Mutex::new(None),
            server_notify: Notify::new(),
            supervisor_selection: Mutex::new(None),
        }
    }

    pub(crate) fn with_server_trigger(mut self) -> Self {
        self.server_fault_enabled = true;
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
            overflow: capture.loops.iter().any(|state| state.overflow),
            membership: loop_snapshot(&capture.loops[LoopKind::Membership.index()]),
            view: loop_snapshot(&capture.loops[LoopKind::View.index()]),
            other_connects: capture.other_connects,
            factory_connects: capture.factory_connects,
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
}

static RUNTIME_ACCESS: Mutex<Option<HostRuntimeAccess>> = Mutex::new(None);

pub(crate) fn install_runtime(access: HostRuntimeAccess) {
    *RUNTIME_ACCESS.lock().expect("runtime access lock") = Some(access);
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

pub(crate) fn install(hooks: Arc<HostTestHooks>) {
    *ACTIVE.lock().expect("host test hooks lock") = Some(hooks);
}

pub(crate) fn clear() {
    *ACTIVE.lock().expect("host test hooks lock") = None;
    *RUNTIME_ACCESS.lock().expect("runtime access lock") = None;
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
    while !path.exists() {
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod capture_tests {
    use super::*;

    async fn record_attempt(
        hooks: &HostTestHooks,
        kind: LoopKind,
        class: LoopResultClass,
        connects: usize,
    ) {
        let id = hooks.begin_loop_attempt(kind);
        CAPTURE_ATTRIBUTION
            .scope(CaptureAttribution { kind, id }, async {
                for _ in 0..connects {
                    hooks.record_capture_connect();
                }
            })
            .await;
        hooks.complete_loop_attempt(kind, id, class);
    }

    async fn phase_snapshot(
        extra_view_connect: bool,
        remove_view_retry_delay: bool,
    ) -> HostCaptureSnapshot {
        let hooks = HostTestHooks::new(None, None);
        hooks.arm_capture();
        record_attempt(
            &hooks,
            LoopKind::Membership,
            LoopResultClass::Recoverable,
            1,
        )
        .await;
        record_attempt(
            &hooks,
            LoopKind::View,
            LoopResultClass::Recoverable,
            if extra_view_connect { 2 } else { 1 },
        )
        .await;
        if remove_view_retry_delay {
            // Negative control: the view retries immediately instead of
            // observing its required one-second recoverable delay.
            record_attempt(&hooks, LoopKind::View, LoopResultClass::Recoverable, 1).await;
            tokio::time::advance(Duration::from_secs(1)).await;
            record_attempt(
                &hooks,
                LoopKind::Membership,
                LoopResultClass::Recoverable,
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
            )
            .await;
            record_attempt(&hooks, LoopKind::View, LoopResultClass::Recoverable, 1).await;
        }
        tokio::time::advance(Duration::from_millis(100)).await;
        let _ = hooks.mark_restore_begin();
        tokio::time::advance(Duration::from_millis(100)).await;
        let _ = hooks.mark_restore_end();
        tokio::time::advance(Duration::from_secs(2)).await;
        record_attempt(&hooks, LoopKind::Membership, LoopResultClass::Success, 1).await;
        record_attempt(&hooks, LoopKind::View, LoopResultClass::Success, 1).await;
        hooks.capture_snapshot()
    }

    #[tokio::test(start_paused = true)]
    async fn capture_phase_positive_and_negative_sensitivity_controls() {
        let positive = phase_snapshot(false, false).await;
        let frames = positive.to_frames();
        let parsed = HostCaptureSnapshot::parse_frames(&frames[0], &frames[1..])
            .expect("capture frame round trip");
        assert_eq!(parsed, positive);
        assert_eq!(positive.validate_phase(), Ok(()));
        assert_eq!(positive.factory_connects, 6);
        assert_eq!(positive.other_connects, 0);

        let extra = phase_snapshot(true, false).await;
        assert_eq!(
            extra.validate_phase(),
            Err(CaptureCheckError::ConnectCount {
                kind: LoopKind::View,
                id: 1,
                connects: 2,
            }),
            "one extra connect inside the tagged view must fail the count oracle"
        );

        let missing_delay = phase_snapshot(false, true).await;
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
    }
}
