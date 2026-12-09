//! D04-C structural publication authority: typed identities, canonical keys,
//! the QPUB v1 pointer codec and pure pointer transitions.
//!
//! This module is deliberately deterministic and I/O-free. It constructs
//! proposed pointer values and canonical ObjectStore keys only. It does not
//! read or write an ObjectStore, contact etcd, perform RPC, hold credentials,
//! allocate grants, verify manifests, CAS the authority pointer, publish
//! history, activate a writer, run retention/GC or prove durable recovery.
//! Those operational responsibilities remain with D04-P1/P2 (initialization),
//! D04-D (grants), D04-E (owner-installation CAS and bounded reconciliation),
//! D04-G2/H (generation publication and recovery) and D04-F/G1 (candidate
//! preparation and history).
//!
//! The QPUB checksum protects persisted product metadata; it is not test
//! certification and does not establish provider behavior, historical
//! provenance or IAM enforcement.

mod codec;
mod keys;
mod transition;
mod types;

pub use keys::{history_key, intent_key, manifest_key, pointer_key, segment_key, state_key};
pub use transition::Transition;
pub use types::{
    CommittedGeneration, CommittedGenerationId, GrantId, InstalledOwner, OwnerEpoch,
    PointerRevision, PointerState, PublicationError, PublicationId, PublicationPointer,
    PublicationResult, RecoveryGeneration, RecoveryOperationId, WriterGrant,
};

#[cfg(test)]
mod tests;
