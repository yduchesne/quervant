//! Distributed Quervant foundation.
//!
//! Coordinator and Query Aggregator remain distinct service boundaries. This
//! crate currently provides the transport-neutral internal service contracts,
//! admission/lifecycle machinery, a bounded finite transport diagnostic
//! producer and the mTLS Tonic/Prost transport that carries them.
//!
//! No distributed search execution is implemented here. The `catalog` module
//! provides only a metadata-only etcd-backed index catalog (D02); the `control`
//! module provides the trusted D03 Coordinator desired-state control plane plus
//! the delivered D04 provisioning, grant-allocation, owner-installation and
//! fenced publication operations. None of these advertises shard readiness,
//! physical placement or query capability.
//!
//! The `publication` module (D04-C) is a deterministic structural layer: typed
//! shard-scoped identities, canonical ObjectStore key construction, the bounded
//! QPUB v1 pointer codec and pure pointer transitions. D04-G1 adds the
//! immutable QINT v1 intent and QHIS v1 history records, bounded strict
//! create/confirm helpers, one coherent validated `CURRENT` observation,
//! generation preservation and the read-only reconciliation engine. Those
//! structural D04-C/D04-G1 layers never advance `CURRENT`, perform a publication
//! compare-and-swap, admit a caller, activate a writer or delete anything; the
//! fenced publication composition is delivered separately by D04-G2, while
//! recovery/activation and retention remain D04-H/I and D14 work.
//!
//! D04-P1 adds only the fenced metadata initialization path: the catalog
//! provisioning lifecycle and records, and Coordinator operations that confirm
//! the exact initial QPUB pointer through bounded read-only ObjectStore calls.
//! No P1 path creates or mutates an object, allocates a grant, publishes,
//! activates or reports readiness.
//!
//! D04-E adds only the trusted operational owner installation
//! (`Coordinator::install_owner`). It admits the exact latest durable grant
//! from a fresh pinned catalog/control anchor and submits at most one
//! exact-token replacement of the canonical QPUB pointer through a qualified
//! `ConditionalObjectStore`, with one bounded read-only reconciliation after
//! any submitted outcome, including a provider-confirmed `Ok(())`, a conflict
//! or an unknown result. A submitted success that observes an expired deadline
//! or local proof before return is `AmbiguousWrite`. It never writes etcd,
//! publishes a generation, enters recovery, activates a writer or reports
//! readiness; the result is an observation of ownership, not an activation
//! token.
//!
//! D04-G2 adds only the fenced operational publisher: a sealed publication
//! caller context, trusted candidate verification through core, admission
//! against a fresh pinned catalog/control anchor, at most one exact-token
//! compare-and-swap on the originally observed `CURRENT` token and a separate
//! authorized read-only reconciliation that requires the exact canonical
//! persisted intent and its actual owner before any outcome access. Every
//! submitted outcome is decided only by the D04-G1 oracle. It never deletes,
//! claims, rebases, refreshes a token, writes etcd, activates a writer or
//! interprets a future recovery generation; D04-H owns recovery, D04-I
//! activation and D14 retention/GC.
//!
//! D04-H adds the privileged recovery-generation barrier as
//! `Coordinator::recover_generation`. A crate-issued `RecoveryAuthorization`
//! for an already-authenticated `PublicationAuthority` principal plus the live
//! Coordinator leader session can close ordinary admission, install the exact
//! Begin barrier, verify the post-barrier committed generation through core,
//! reset only the existing allocation domain, finish the barrier and reopen
//! admission. Ordinary failover never advances recovery generation, and every
//! uncertain acknowledgment remains `AmbiguousWrite` unless exact durable and
//! ObjectStore state confirms application.
//!
//! D05-A adds durable incarnation enrolment (`enrollment`): the immutable
//! operator roster, the canonical QENR v1 count/binding/denial records and the
//! fenced Coordinator `with_enrollment` path that bootstraps, enrols and
//! revokes through a dedicated admission-validated transaction route. etcd is
//! authoritative for every binding; there is no cache or ObjectStore mirror.
//! The crate-internal caller issuer compares an already authenticated D01 peer
//! with the persisted tuple and current D03 epoch/live proof, so a request,
//! grant, old binding or stale connection cannot mint a caller. D05 grant and
//! desired-state writes compare each participant's denial absent.
//!
//! D05-B adds the pure static cluster-capacity policy (`capacity`). It binds an
//! operator roster to one exact admitted D03 view, folds already supplied
//! physical charges into bounded per-node totals and answers placement/open
//! eligibility without I/O, tasks, locks or durable authority. The D03-only
//! scheduler and its four-pending-reader limit remain unchanged; live
//! reservations, physical opens and scheduling composition are later D05 work.
//!
//! D05-B2 adds the crate-private bounded local lifecycle owner (`local`). One
//! owner is bound to a single validated D05-B node entry and owns a finite
//! queue, at most sixteen reader plus eight writer operation records, checked
//! monotone local generations, model pins, cooperative cancellation and owned
//! cleanup. A new admission is possible only from the private proof seam and a
//! successful D05-B capacity decision; D05-B2 ships no production proof issuer,
//! start route or physical reader/writer. The same owner exposes the node-wide
//! in-flight call semaphore and integer GET token bucket as a scoped
//! `ObjectStore` wrapper for admitted operations only. Drain, deadline,
//! revocation and shutdown close admission immediately but never assert
//! physical termination or refund an unresolved reservation.
//!
//! Production publication caller issuance remains closed to external API
//! consumers: this build exposes no enrolment RPC, production host or writer
//! RPC, and node/recovery caller issuance stays crate-internal. Activation and
//! wire publication remain later D05 work.

#![forbid(unsafe_code)]

// The crate's own real-service acceptance cases reuse the existing `tests/`
// fixture modules by `#[path]`, and those modules address the crate by name.
extern crate self as quervant_distributed;

pub mod capacity;
pub mod catalog;
pub mod control;
pub mod enrollment;
pub mod host;
// B2 has no production proof issuer, host or physical activation route; every
// item is crate-private and exercised by the native in-module tests. D05-C/F and
// G2 wire the real sources before this module gains a production caller.
#[allow(dead_code)]
mod local;
pub mod publication;
pub mod rpc;
pub mod service;
#[cfg(test)]
mod test_diagnostics;

/// Returns the underlying core crate's project identifier.
#[must_use]
pub const fn core_project_name() -> &'static str {
    quervant_core::project_name()
}

#[cfg(test)]
mod tests {
    #[test]
    fn depends_on_standalone_core() {
        assert_eq!(super::core_project_name(), "quervant-core");
    }
}
