//! Trusted embedded Coordinator control plane (D03).
//!
//! Status: **metadata-only desired placement**. This module provides a bounded,
//! single-authority control plane over real etcd: a durable leadership term and
//! lease, per-node incarnations, one durable desired-state record written only
//! through fenced CAS, and a deterministic sticky scheduler.
//!
//! D04-P1 adds the fenced metadata-only provisioning operations
//! (`begin_provisioning`, `confirm_provisioning_shard`, `finish_provisioning`).
//! They own leadership proof, submit only the approved catalog plans through a
//! dedicated provisioning transaction route and read the exact initial QPUB
//! pointer through a provider-neutral `ObjectStore` (never writing one).
//!
//! D04-P2 adds `initialize_provisioning_shard`, which creates the one canonical
//! initial QPUB pointer through an externally qualified
//! `ConditionalObjectStore` before committing the existing guarded progress
//! transaction. It performs at most one strict create and never overwrites,
//! repairs or deletes an existing authority object.
//!
//! D04-E adds `install_owner`, the trusted operational owner installation. It
//! admits the exact latest durable grant through a fresh pinned catalog/control
//! anchor and submits at most one exact-token replacement of the canonical QPUB
//! pointer through an externally qualified `ConditionalObjectStore`. It reports
//! observed ownership only: it never writes etcd, publishes a generation,
//! enters or completes recovery, activates a writer or provides readiness.
//!
//! D04-G2 adds `publish_generation`, `reconcile_publication` and the trusted
//! crate-internal `recover_publication` path. Publication requires the local
//! leader proof, a sealed publication caller (`publication::PublicationCaller`)
//! whose node/recovery forms are minted only inside this crate, fresh pinned
//! admission of the exact latest grant and generation-1 `NORMAL` gate,
//! independent core candidate verification, preserve-before-advance history,
//! one immutable intent and at most one exact-token compare-and-swap on the
//! originally observed `CURRENT` token. Every submitted outcome is decided only
//! by the D04-G1 read-only oracle; reconciliation takes no write admission and
//! first requires the exact canonical persisted QINT and its actual owner.
//! Production caller issuance stays closed until D05 supplies durable
//! incarnation enrolment, and no transport or RPC is added.
//!
//! It deliberately does **not** grant writers, publish shards, verify manifests,
//! start or stop data-plane work, or provide any query-readiness API. Node
//! membership and reported readiness are typed observations, not attested
//! data-plane readiness. `D04-H`/`D05`/`D13`/`D14` own recovery barriers, true
//! generation/manifest activation, operational APIs and retention/GC.
//!
//! All decisions are taken from one fresh linearizable D02 catalog anchor plus
//! exact pinned reads; there are no watches or caches. Every mutation is one
//! atomic transaction guarded by the exact catalog meta, term, state, leader
//! lease and node epoch/live observations it read.

mod backend;
mod codec;
mod driver;
mod etcd;
mod scheduler;
mod store;

pub mod types;

pub use driver::{ControlReader, Coordinator, NodeAgent, bootstrap_control};
pub use etcd::ControlEndpoints;
pub use types::{
    Advertisement, Assignment, AssignmentRevision, AssignmentRole, BeginOutcome, ChangeOutcome,
    ConfirmOutcome, ControlError, ControlResult, ControlView, CoordinatorId, CoordinatorTick,
    DEFAULT_POLICY, Diagnostic, FailureDomain, FinishOutcome, Incarnation, LeaderObservation,
    LeadershipTerm, ManagedIndexView, NodeCapacity, NodeId, NodeMode, NodeProfile, NodeStatus,
    NodeTick, NodeView, ObservedReader, OwnershipInstallation, PlacementPolicy, ReaderMode,
    ReaderPlacementView, ReaderReport, ReportRequest, RoleMask, ShardPlacementView,
};

#[cfg(test)]
mod tests;
