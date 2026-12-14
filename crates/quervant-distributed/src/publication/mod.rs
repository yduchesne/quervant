//! D04-C structural publication authority: typed identities, canonical keys,
//! the QPUB v1 pointer codec and pure pointer transitions, plus the D04-G1
//! durable metadata records and bounded helpers.
//!
//! The D04-C layer is deliberately deterministic and I/O-free. It constructs
//! proposed pointer values and canonical ObjectStore keys only. It does not
//! read or write an ObjectStore, contact etcd, perform RPC, hold credentials,
//! allocate grants, verify manifests, CAS the authority pointer, publish
//! history, activate a writer, run retention/GC or prove durable recovery.
//!
//! D04-G1 adds the immutable QINT v1 intent and QHIS v1 history records, the
//! bounded strict create/confirm helpers, one bounded coherent authority
//! observation with validated committed-intent proof, generation preservation
//! and the read-only reconciliation engine. It never advances `CURRENT`, never
//! performs a compare-and-swap, never admits a caller and never deletes a
//! record. Those operational responsibilities remain with D04-G2/H (publication
//! admission/recovery), D04-I (activation) and D14 (retention/GC).
//!
//! D04-G2 adds only the fenced operational publisher: a sealed publication
//! caller context whose node and recovery forms are minted exclusively inside
//! this crate, the trusted candidate verifier, admission against a fresh pinned
//! catalog/control anchor, at most one exact-token compare-and-swap on the
//! originally observed `CURRENT` token and the separate authorized read-only
//! reconciliation. Historical confirmation requires the exact canonical
//! persisted QINT and, for a node caller, its actual owner before any G1
//! outcome access. It never deletes, claims, rebases, refreshes a token or
//! activates a writer; D04-H owns recovery, D04-I activation and D14
//! retention/GC.
//!
//! D04-H composes these structural primitives with the privileged control
//! plane: it closes ordinary admission, installs the exact recovery barrier,
//! verifies the post-barrier committed generation through core, resets the
//! existing allocation domain, finishes the barrier and reopens admission. It
//! never reconstructs a pointer from etcd, deletes a record, repairs missing
//! metadata or activates a writer; D14 still owns controlled restore and
//! retention.
//!
//! The QPUB and metadata checksums protect persisted product metadata; they are
//! not test certification and do not establish provider behavior, historical
//! provenance or IAM enforcement.

mod caller;
mod codec;
mod keys;
mod metadata;
mod metadata_codec;
mod publish;
mod transition;
mod types;

pub use caller::{CallerError, MAX_ENROLLED_PRINCIPAL_BYTES, NodeEnrollment, PublicationCaller};
pub use keys::{history_key, intent_key, manifest_key, pointer_key, segment_key, state_key};
pub(crate) use metadata::read_persisted_intent;
pub use metadata::{
    AuthorityObservation, MetadataError, PublicationHistory, PublicationIntent, PublishAttempt,
    ReconcileOutcome, create_or_confirm_intent, preserve_current_history,
    read_authority_observation, reconcile_attempt,
};
pub use publish::{AdmissionFailure, PublicationVerifier, PublishError, canonical_data_prefix};
pub(crate) use publish::{
    checked_successor, map_metadata, map_publication, map_submitted_metadata, verify_candidate,
};
pub use transition::Transition;
pub use types::{
    CommittedGeneration, CommittedGenerationId, GrantId, InstalledOwner, OwnerEpoch,
    PointerRevision, PointerState, PublicationError, PublicationId, PublicationPointer,
    PublicationResult, RecoveryGeneration, RecoveryOperationId, WriterGrant,
};

#[cfg(test)]
pub(crate) mod metadata_tests;
#[cfg(test)]
mod publish_tests;
#[cfg(test)]
mod tests;
