//! D02 durable index catalog and fixed routing topology.
//!
//! Status: **metadata-only**. This module provides an embedded, trusted catalog
//! API backed by real etcd v3. It owns logical cluster/index/shard identity,
//! versioned core schema descriptors, the metadata-only
//! `Creating`/`DeletingUnprovisioned`/`Deleted` lifecycle, pinned linearizable
//! views, bounded pages and atomic conditional mutations with immutable
//! operation receipts.
//!
//! D04-P1 appends the authorized `Provisioning` and `Provisioned` lifecycle
//! states, the durable provisioning progress record, the two explicit initial
//! publication-domain records and their exact keys/decoders. That metadata is
//! written only through the Coordinator's dedicated fenced provisioning
//! transaction route; the catalog itself still performs no ObjectStore I/O.
//!
//! It deliberately does **not** implement shard placement, writer fencing,
//! shard publication, physical deletion, index-set authorization, query
//! execution or any notion of readiness. Those belong to D03/D04/D05/D08/D13/
//! D14. No catalog metadata here is evidence that a shard exists or is active.
//!
//! The only durable authority is etcd; local memory is never authoritative.
//! D03 desired placement lives in the separate `control` module, which reads
//! the catalog only through the crate-private bridge in `store` and submits
//! only the approved provisioning plans through the provisioning route.

pub(crate) mod codec;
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
    MutationReceipt, OperationId, ProvisioningOperationId, RoutingTopology, SchemaVersion,
};

#[cfg(test)]
mod provisioning_tests;

#[cfg(test)]
mod tests;
