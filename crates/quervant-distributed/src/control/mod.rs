//! Trusted embedded Coordinator control plane (D03).
//!
//! Status: **metadata-only desired placement**. This module provides a bounded,
//! single-authority control plane over real etcd: a durable leadership term and
//! lease, per-node incarnations, one durable desired-state record written only
//! through fenced CAS, and a deterministic sticky scheduler.
//!
//! It deliberately does **not** grant writers, publish shards, verify manifests,
//! start or stop data-plane work, or provide any query-readiness API. Node
//! membership and reported readiness are typed observations, not attested
//! data-plane readiness. `D04`/`D05`/`D13`/`D14` own publication, true
//! generation/manifest activation, operational APIs and recovery.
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
    Advertisement, Assignment, AssignmentRevision, AssignmentRole, ChangeOutcome, ControlError,
    ControlResult, ControlView, CoordinatorId, CoordinatorTick, DEFAULT_POLICY, Diagnostic,
    FailureDomain, Incarnation, LeaderObservation, LeadershipTerm, ManagedIndexView, NodeCapacity,
    NodeId, NodeMode, NodeProfile, NodeStatus, NodeTick, NodeView, ObservedReader, PlacementPolicy,
    ReaderMode, ReaderPlacementView, ReaderReport, ReportRequest, RoleMask, ShardPlacementView,
};

#[cfg(test)]
mod tests;
