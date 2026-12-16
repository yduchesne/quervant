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

use tokio::sync::watch;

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
}

impl HostCycleSnapshot {
    /// Render one fixed, bounded, tab-separated test frame line.
    pub(crate) fn to_frame(self) -> String {
        format!(
            "QVCYCLE\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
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
        )
    }

    /// Parse one fixed test frame line; any malformed frame is `None`.
    pub(crate) fn parse_frame(line: &str) -> Option<Self> {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() != 23 || parts[0] != "QVCYCLE" {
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
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BlockPoint {
    Membership,
    Reconcile,
}

pub(crate) struct HostTestHooks {
    pub(crate) block_membership_file: Option<PathBuf>,
    pub(crate) block_reconcile_file: Option<PathBuf>,
    latest: watch::Sender<Option<HostCycleSnapshot>>,
    authority_channels: AtomicU64,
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
            latest,
            authority_channels: AtomicU64::new(0),
        }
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

pub(crate) fn install(hooks: Arc<HostTestHooks>) {
    *ACTIVE.lock().expect("host test hooks lock") = Some(hooks);
}

pub(crate) fn clear() {
    *ACTIVE.lock().expect("host test hooks lock") = None;
}

pub(crate) fn active() -> Option<Arc<HostTestHooks>> {
    ACTIVE.lock().expect("host test hooks lock").clone()
}

pub(crate) fn record_authority_channel() {
    if let Some(hooks) = active() {
        hooks.record_authority_channel();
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
