//! D05 durable incarnation enrolment (QENR v1).
//!
//! This module owns the canonical operator-configured roster and the durable
//! QENR records that bind one authenticated D01 SearchNode principal and leaf
//! fingerprint to exactly one node incarnation. etcd remains authoritative: no
//! cache or ObjectStore mirror exists, and every operation re-reads a fresh
//! pinned revision.
//!
//! The module is deliberately structural: it constructs and validates canonical
//! keys, records and roster entries. It performs no I/O and issues no caller.
//! Only the trusted Coordinated control path (see
//! [`crate::control::Coordinator`]) bootstraps, enrols or revokes, and only the
//! crate-internal issuer in [`crate::control`] can mint a current publication
//! caller.

mod codec;
mod keys;
mod roster;

pub use codec::{MAX_ENROLLMENT_RECORD_BYTES, MAX_ENROLMENTS};
pub use keys::ENROLLMENT_PREFIX;
pub use roster::{EnrollmentEntry, EnrollmentRoster, MAX_ENROLLMENT_PRINCIPAL_BYTES};

pub(crate) use codec::{
    BindingRecord, decode_binding, decode_count, decode_denial, encode_binding, encode_count,
    encode_denial,
};
pub(crate) use keys::{
    EnrollmentKey, classify_enrollment_key, count_key, denial_key, leaf_key, node_key, prefix,
    principal_key,
};

#[cfg(test)]
mod tests;
