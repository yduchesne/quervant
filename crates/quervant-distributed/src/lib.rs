//! Distributed Quervant foundation.
//!
//! Coordinator and Query Aggregator remain distinct service boundaries. This
//! crate currently provides the transport-neutral internal service contracts,
//! admission/lifecycle machinery, a bounded finite transport diagnostic
//! producer and the mTLS Tonic/Prost transport that carries them.
//!
//! No distributed search execution is implemented here. The `catalog` module
//! provides only a metadata-only etcd-backed index catalog (D02); the `control`
//! module provides a trusted metadata-only Coordinator control plane (D03).
//! Neither advertises shard readiness, physical placement or query capability.
//!
//! The `publication` module (D04-C) is a deterministic structural layer: typed
//! shard-scoped identities, canonical ObjectStore key construction, the bounded
//! QPUB v1 pointer codec and pure pointer transitions. D04-G1 adds the
//! immutable QINT v1 intent and QHIS v1 history records, bounded strict
//! create/confirm helpers, one coherent validated `CURRENT` observation,
//! generation preservation and the read-only reconciliation engine. Neither
//! layer advances `CURRENT`, performs a publication compare-and-swap, admits a
//! caller, activates a writer or deletes anything; those remain D04-G2/H/I and
//! D14 work.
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

#![forbid(unsafe_code)]

pub mod catalog;
pub mod control;
pub mod publication;
pub mod rpc;
pub mod service;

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
