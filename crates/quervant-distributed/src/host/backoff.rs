//! Bounded retry timing for recoverable host connection failures.
//!
//! The sequence is exactly 1, 2, 4 then 5 seconds capped, reset on success. It
//! never changes or extends a control proof deadline; callers revalidate their
//! original monotonic proof independently on every attempt.

use std::time::Duration;

use crate::control::ControlError;

const DELAYS_SECONDS: [u64; 4] = [1, 2, 4, 5];

/// One small deterministic consecutive-failure backoff state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RetryBackoff {
    consecutive: u32,
}

impl RetryBackoff {
    pub(crate) const fn new() -> Self {
        Self { consecutive: 0 }
    }

    /// Reset the sequence after a completed successful host operation.
    pub(crate) fn reset(&mut self) {
        self.consecutive = 0;
    }

    /// Delay after the next recoverable failure, advancing the bounded
    /// 1/2/4/5-second sequence.
    pub(crate) fn next_delay(&mut self) -> Duration {
        let index = usize::try_from(self.consecutive)
            .unwrap_or(usize::MAX)
            .min(DELAYS_SECONDS.len() - 1);
        self.consecutive = self.consecutive.saturating_add(1);
        Duration::from_secs(DELAYS_SECONDS[index])
    }

    /// Observe one fixed delay without advancing state (used by a completed
    /// healthy iteration whose next observation is scheduled one second later).
    pub(crate) const fn steady_delay(&self) -> Duration {
        Duration::from_secs(1)
    }
}

/// Whether a control failure is a recoverable transport/connection failure
/// that may retry under the original proof deadline.
pub(crate) const fn is_recoverable_transport(error: ControlError) -> bool {
    matches!(
        error,
        ControlError::Unavailable
            | ControlError::Deadline
            | ControlError::Conflict
            | ControlError::SnapshotExpired
            | ControlError::AmbiguousWrite
            | ControlError::LeaseUncertain
    )
}

/// Whether a control failure is a fatal host identity/proof loss that must
/// close admission and terminate this process identity.
pub(crate) const fn is_fatal_control(error: ControlError) -> bool {
    matches!(
        error,
        ControlError::LeaseLost
            | ControlError::PermissionDenied
            | ControlError::WrongCluster
            | ControlError::UnsupportedFormat
            | ControlError::CorruptMetadata
            | ControlError::Revoked
            | ControlError::StaleAssignment
            | ControlError::InvalidLifecycle
            | ControlError::NotLeader
            | ControlError::InvalidInput
            | ControlError::LimitExceeded
            | ControlError::NotInitialized
            | ControlError::AlreadyInitialized
            | ControlError::NotFound
            | ControlError::NodeBusy
            | ControlError::InvalidTransition
            | ControlError::StaleEntry
            | ControlError::OperationConflict
            | ControlError::MissingAuthority
            | ControlError::InvalidAuthority
    )
}
