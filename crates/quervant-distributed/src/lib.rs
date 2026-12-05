//! Distributed Quervant foundation.
//!
//! Coordinator and Query Aggregator remain distinct service boundaries. This
//! crate currently provides the transport-neutral internal service contracts,
//! admission/lifecycle machinery, a bounded finite transport diagnostic
//! producer and the mTLS Tonic/Prost transport that carries them.
//!
//! No distributed search execution is implemented here.

#![forbid(unsafe_code)]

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
