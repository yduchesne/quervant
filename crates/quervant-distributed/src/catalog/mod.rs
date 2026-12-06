//! D02 durable index catalog and fixed routing topology.
//!
//! Status: **metadata-only**. This module provides an embedded, trusted catalog
//! API backed by real etcd v3. It owns logical cluster/index/shard identity,
//! versioned core schema descriptors, a metadata-only
//! `Creating`/`DeletingUnprovisioned`/`Deleted` lifecycle, pinned linearizable
//! views, bounded pages and atomic conditional mutations with immutable
//! operation receipts.
//!
//! It deliberately does **not** implement shard placement, writer fencing,
//! shard publication, physical deletion, index-set authorization, query
//! execution or any notion of readiness. Those belong to D03/D04/D05/D08/D13/
//! D14. No catalog metadata here is evidence that a shard exists or is active.
//!
//! The only durable authority is etcd; local memory is never authoritative.
//! D03 desired placement lives in the separate `control` module, which reads
//! the catalog only through the crate-private bridge in `store`.

mod codec;
pub(crate) mod kv;
pub(crate) mod store;

pub mod etcd;
pub mod schema;
pub mod selection;
pub mod types;

pub use etcd::{EtcdCatalog, EtcdCatalogConfig};
pub use schema::SchemaDescriptor;
pub use types::{
    CatalogEntry, CatalogError, CatalogPage, CatalogResult, CatalogVersion, CatalogView, ClusterId,
    EntryVersion, IndexId, IndexLifecycle, IndexMetadata, IndexName, LogicalShardId,
    MutationReceipt, OperationId, RoutingTopology, SchemaVersion,
};

#[cfg(test)]
mod tests;
