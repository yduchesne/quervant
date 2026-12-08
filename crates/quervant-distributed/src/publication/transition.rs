//! Pure, non-mutating publication-pointer transitions (D04-C).
//!
//! These functions validate structural relationships and construct a proposed
//! successor. They perform no authorization, ObjectStore write, etcd
//! transaction, provider CAS, credential check, activation or durable
//! publication. A `Changed` value is not evidence that anything was applied;
//! the operational owner remains D04-E/G2/H/I.

use crate::catalog::LogicalShardId;

use super::types::{
    CommittedGeneration, CommittedGenerationId, InstalledOwner, PointerRevision, PointerState,
    PublicationError, PublicationPointer, PublicationResult, RecoveryGeneration,
    RecoveryOperationId,
};

/// The result of a pure pointer transition.
///
/// `Unchanged` carries no replacement bytes: it proves only that the requested
/// operation is structurally a replay under the exact current record. It is
/// not durable publication, authorization, provider CAS or activation.
// The approved public contract carries the complete proposed pointer in
// `Changed`; boxing it would add an allocation and drop `Copy`. The size
// difference is deliberate, not an accidental large variant.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transition {
    /// A validated proposed successor was constructed.
    Changed(PublicationPointer),
    /// The request is exactly a structural replay; no replacement bytes exist.
    Unchanged,
}

fn checked_next_revision(
    pointer: &PublicationPointer,
    expected_revision: PointerRevision,
) -> PublicationResult<PointerRevision> {
    if expected_revision != pointer.revision {
        return Err(PublicationError::RevisionMismatch);
    }
    pointer.revision.checked_next()
}

fn validated(pointer: PublicationPointer) -> PublicationResult<Transition> {
    pointer.validate().map_err(|error| match error {
        PublicationError::LimitExceeded | PublicationError::UnsupportedFormat => error,
        _ => PublicationError::InvalidInput,
    })?;
    Ok(Transition::Changed(pointer))
}

impl PublicationPointer {
    /// Propose installation of a validated owner for the current recovery
    /// generation.
    ///
    /// The pointer must be `Normal`; the grant must match the pointer's shard,
    /// recovery generation and proposed epoch. An identical complete owner is
    /// a structural replay (`Unchanged`) even with a stale expected revision.
    /// The future operational caller must still establish fresh admission.
    pub fn install_owner(
        &self,
        expected_revision: PointerRevision,
        grant_shard: LogicalShardId,
        grant_recovery: RecoveryGeneration,
        proposed_owner: InstalledOwner,
    ) -> PublicationResult<Transition> {
        if grant_shard != self.shard {
            return Err(PublicationError::WrongShard);
        }
        if self.state != PointerState::Normal {
            return Err(PublicationError::InvalidState);
        }
        if grant_recovery != self.recovery_generation
            || proposed_owner.grant_id().recovery_generation() != self.recovery_generation
        {
            return Err(PublicationError::RecoveryMismatch);
        }
        if proposed_owner.grant_id().owner_epoch() != proposed_owner.epoch() {
            return Err(PublicationError::OwnerMismatch);
        }

        if let Some(current) = self.owner {
            if current == proposed_owner {
                return Ok(Transition::Unchanged);
            }
            if proposed_owner.epoch() < current.epoch() {
                return Err(PublicationError::EpochNotIncreasing);
            }
            if proposed_owner.epoch() == current.epoch() {
                return Err(PublicationError::OwnerConflict);
            }
        }

        let revision = checked_next_revision(self, expected_revision)?;
        let mut successor = *self;
        successor.revision = revision;
        successor.owner = Some(proposed_owner);
        validated(successor)
    }

    /// Propose publication of the exact successor committed generation.
    ///
    /// There is no publish no-op. An exact repeated candidate or stale
    /// publication must use the separate D04-G2 authenticated read-only
    /// reconciliation, which verifies immutable intent/history.
    pub fn publish_generation(
        &self,
        expected_revision: PointerRevision,
        request_shard: LogicalShardId,
        request_recovery: RecoveryGeneration,
        expected_owner: InstalledOwner,
        expected_base: Option<CommittedGeneration>,
        candidate: CommittedGeneration,
    ) -> PublicationResult<Transition> {
        if request_shard != self.shard {
            return Err(PublicationError::WrongShard);
        }
        if self.state != PointerState::Normal {
            return Err(PublicationError::InvalidState);
        }
        if request_recovery != self.recovery_generation {
            return Err(PublicationError::RecoveryMismatch);
        }
        if self.owner != Some(expected_owner) {
            return Err(PublicationError::OwnerMismatch);
        }
        if expected_base != self.committed {
            return Err(PublicationError::BaseMismatch);
        }

        let revision = checked_next_revision(self, expected_revision)?;
        let expected_generation = match self.committed {
            Some(base) => base.generation().checked_next()?,
            None => CommittedGenerationId::new(1).map_err(|_| PublicationError::InvalidInput)?,
        };
        if candidate.generation() != expected_generation {
            return Err(PublicationError::GenerationMismatch);
        }

        let mut successor = *self;
        successor.revision = revision;
        successor.committed = Some(candidate);
        validated(successor)
    }

    /// Propose the recovery barrier from `source` to its checked successor.
    ///
    /// A matching `Recovering` operation, or the same completed operation with
    /// no later owner installation, is a structural replay (`Unchanged`). A
    /// later installed owner, a newer operation or a stale pair is never
    /// rebound.
    pub fn begin_recovery(
        &self,
        expected_revision: PointerRevision,
        request_shard: LogicalShardId,
        source: RecoveryGeneration,
        operation: RecoveryOperationId,
    ) -> PublicationResult<Transition> {
        if request_shard != self.shard {
            return Err(PublicationError::WrongShard);
        }
        let expected_operation = RecoveryOperationId::from_source(source)?;
        if operation != expected_operation {
            return Err(PublicationError::OperationMismatch);
        }

        if self.recovery_operation == Some(operation)
            && self.recovery_generation == operation.target()
        {
            return match self.state {
                PointerState::Recovering => Ok(Transition::Unchanged),
                PointerState::Normal if self.owner.is_none() => Ok(Transition::Unchanged),
                PointerState::Normal => Err(PublicationError::InvalidState),
            };
        }

        if self.state != PointerState::Normal {
            return Err(PublicationError::InvalidState);
        }
        if self.recovery_generation != source {
            return Err(PublicationError::RecoveryMismatch);
        }

        let revision = checked_next_revision(self, expected_revision)?;
        let mut successor = *self;
        successor.revision = revision;
        successor.recovery_generation = operation.target();
        successor.state = PointerState::Recovering;
        successor.recovery_operation = Some(operation);
        successor.owner = None;
        validated(successor)
    }

    /// Propose completion of the bound recovery operation.
    ///
    /// This is structural replay only: D04-H must establish reconciliation and
    /// authorization before using a completed barrier. A later owner
    /// installation or a different operation is rejected.
    pub fn finish_recovery(
        &self,
        expected_revision: PointerRevision,
        request_shard: LogicalShardId,
        operation: RecoveryOperationId,
    ) -> PublicationResult<Transition> {
        if request_shard != self.shard {
            return Err(PublicationError::WrongShard);
        }
        if self.recovery_generation != operation.target() {
            return Err(PublicationError::RecoveryMismatch);
        }

        match self.state {
            PointerState::Recovering => {
                if self.recovery_operation != Some(operation) {
                    return Err(PublicationError::OperationMismatch);
                }
                let revision = checked_next_revision(self, expected_revision)?;
                let mut successor = *self;
                successor.revision = revision;
                successor.state = PointerState::Normal;
                successor.owner = None;
                validated(successor)
            }
            PointerState::Normal => {
                if self.recovery_operation != Some(operation) {
                    return Err(PublicationError::OperationMismatch);
                }
                if self.owner.is_some() {
                    return Err(PublicationError::InvalidState);
                }
                Ok(Transition::Unchanged)
            }
        }
    }
}
