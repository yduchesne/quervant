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
//! QPUB v1 pointer codec and pure pointer transitions. It performs no
//! ObjectStore, etcd, network or credential I/O and asserts no durable
//! publication, provider CAS, authorization or activation.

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
