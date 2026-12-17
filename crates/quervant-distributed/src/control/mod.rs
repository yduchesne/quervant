//! Trusted embedded Coordinator control plane (D03) with the delivered D04
//! provisioning, allocation, ownership and publication operations.
//!
//! Status: **durably authoritative desired placement**. D03 provides a bounded,
//! single-authority control plane over real etcd: a durable leadership term and
//! lease, per-node incarnations, one durable desired-state record written only
//! through fenced CAS, and a deterministic sticky scheduler. Each D03
//! desired-state mutation is exactly one guarded etcd transaction bound to the
//! catalog meta, term, state, leader lease and node epoch/live observations it
//! read. D04 adds distinct provisioning, grant-allocation, owner-installation
//! and publication operations; there is no cross-store atomic transaction.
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
//! D04-D adds `allocate_writer_grant`, which commits the exact durable writer
//! grant as one guarded etcd transaction. It allocates a grant only; it does not
//! install an owner, publish, activate or report readiness.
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
//! admission of the exact latest grant and the matching unleased `NORMAL` gate
//! at the requested recovery generation, independent core candidate
//! verification, preserve-before-advance history,
//! one immutable intent and at most one exact-token compare-and-swap on the
//! originally observed `CURRENT` token. Every submitted outcome is decided only
//! by the D04-G1 read-only oracle; reconciliation takes no write admission and
//! first requires the exact canonical persisted QINT and its actual owner.
//! Production caller issuance stays closed until D05 supplies durable
//! incarnation enrolment, and no transport or RPC is added.
//!
//! D04-H adds `recover_generation`, the privileged per-shard recovery barrier.
//! It closes ordinary admission, installs the exact Begin barrier, verifies the
//! post-barrier committed generation through core, resets only the existing
//! allocation domain, finishes the barrier and reopens admission through a
//! fenced etcd transaction. Generation 1 is only the initial provisioned gate;
//! after reopening, ordinary grant allocation, owner installation and
//! publication admit the matching unleased `NORMAL` gate, current pointer
//! generation and allocation generation.
//!
//! D05-D adds the unverified reader `ReportedEmpty` observation (format-1 tag 4,
//! no generation/digest payload) and the guarded reporting path used by the
//! local reader lifecycle. A guarded `NodeAgent` refuses every direct
//! caller-supplied report; only the crate-private lifecycle bridge may derive a
//! report from an exact local status. Reports are observations: they never
//! create a reader, grant readiness, release a reservation or authorize
//! retirement, and a report may become stale immediately after emission.
//!
//! The module can therefore allocate writer grants, independently verify
//! candidate manifests through core, and publish generations. Publication's
//! conditional ObjectStore pointer transition is a distinct D04 operation from
//! the guarded etcd transactions above: the pointer transition is not atomic
//! with any etcd mutation, and no cross-store atomic transaction is claimed.
//! No public writer RPC, writer activation or query readiness is delivered
//! here, and D14 retention/restore remains undelivered. Node membership and
//! reported readiness are typed observations, not attested data-plane
//! readiness. `D05`/`D13`/`D14` own true generation/manifest activation,
//! operational APIs and retention/restore.
//!
//! All decisions are taken from one fresh linearizable D02 catalog anchor plus
//! exact pinned reads; there are no watches or caches. Every etcd mutation is
//! one guarded etcd transaction bound to the exact catalog meta, term, state,
//! leader lease and node epoch/live observations it read; ObjectStore pointer
//! changes are conditional writes with their own exact-token guards.

pub(crate) mod activation;
mod backend;
mod codec;
mod driver;
mod etcd;
pub(crate) mod lifecycle;
pub(crate) mod placement;
mod scheduler;
mod store;

pub mod types;

pub(crate) use backend::Connector;
#[cfg(test)]
pub(crate) use backend::{
    ActivationTxn, ControlBackend, ControlCompare, ControlTxn, DesiredTxn, EnrollmentTxn, GrantTxn,
    LeaseReply, ProvisioningTxn, RecoveryTxn,
};
#[cfg(test)]
pub(crate) use backend::{leader_key, live_key, state_key};
#[cfg(test)]
pub(crate) use codec::{decode_leader, decode_live, decode_state, encode_live, encode_state};
pub use driver::{ControlReader, Coordinator, NodeAgent, bootstrap_control};
pub(crate) use driver::{CoordinatorDriver, GuardedReportOutcome, lookup_enrollment_fresh};
pub use etcd::ControlEndpoints;
#[cfg(test)]
pub(crate) use etcd::EtcdControlBackend;
pub(crate) use etcd::EtcdFactory;
#[cfg(test)]
pub(crate) use etcd::{CONTROL_READ_CATEGORIES, ControlReadCategory, ControlReadProbe};
pub use types::{
    Advertisement, Assignment, AssignmentRevision, AssignmentRole, BeginOutcome, ChangeOutcome,
    ConfirmOutcome, ControlError, ControlResult, ControlView, CoordinatorId, CoordinatorTick,
    DEFAULT_POLICY, Diagnostic, FailureDomain, FinishOutcome, Incarnation, LeaderObservation,
    LeadershipTerm, ManagedIndexView, NodeCapacity, NodeId, NodeMode, NodeProfile, NodeStatus,
    NodeTick, NodeView, ObservedReader, OwnershipInstallation, PlacementPolicy, ReaderMode,
    ReaderPlacementView, ReaderReport, RecoveryAuthorization, RecoveryOutcome, ReportRequest,
    RoleMask, ShardPlacementView,
};

#[cfg(test)]
mod tests;
