//! D05-A durable incarnation enrolment and sealed caller binding.
//!
//! QENR v1 records bind one D01 authenticated SearchNode identity to exactly
//! one node incarnation under both configured cluster identities. The three
//! immutable reverse indexes (principal, leaf fingerprint, node/incarnation)
//! always hold byte-identical complete tuples; the shared lifetime counter is
//! incremented atomically with the first binding and is never rewritten. A
//! permanent denial record blocks both current and historical admission.
//!
//! Enrolment state is written only through the dedicated fenced
//! [`crate::control`] transaction route, never through the D02 `Kv::txn` seam
//! or an ordinary control transaction. Reads are exact point reads at one
//! pinned revision; there is no history scan, cache or background task.
//!
//! This module does not add an enrolment RPC, publication RPC, host activation,
//! transport dispatch, node Authority credential or Core change.

mod authority;
mod codec;
mod config;
mod keys;
mod proofs;
mod store;

#[cfg(test)]
mod tests;

pub use codec::EnrollmentBinding;
pub use config::{EnrollmentConfig, EnrollmentPeer};
pub use store::{
    BindOutcome, BootstrapOutcome, DenialOutcome, EnrollmentObservation, HistoricalBinding,
};

pub(crate) use authority::EnrollmentAuthority;
pub(crate) use codec::{decode_binding, decode_count, decode_denial};
#[cfg(test)]
pub(crate) use codec::{encode_binding, encode_count, encode_denial};
pub(crate) use keys::{
    EnrollmentKey, MAX_ENROLLMENT_COUNT, MAX_ENROLLMENT_VALUE_BYTES, classify, count_key,
    enrollment_prefix, leaf_key, node_key, principal_key, revoked_key,
};
pub(crate) use proofs::EnrollmentProofSet;

use std::fmt;

use crate::control::ControlError;

/// A typed enrolment/identity rejection.
///
/// No variant carries a principal, certificate, key or record byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnrollmentError {
    /// The underlying control operation failed.
    Control(ControlError),
    /// The authenticated identity is not in the configured allowlist.
    UnknownPeer,
    /// The authenticated role is not a SearchNode.
    WrongRole,
    /// The principal has a permanent denial record.
    Revoked,
    /// The durable binding exists but current membership/leadership does not.
    NotCurrent,
    /// No binding exists for this exact identity.
    NotBound,
    /// The persisted tuple is partial, inconsistent or malformed.
    Corrupt,
}

impl From<ControlError> for EnrollmentError {
    fn from(error: ControlError) -> Self {
        match error {
            ControlError::CorruptMetadata => Self::Corrupt,
            ControlError::Revoked => Self::Revoked,
            other => Self::Control(other),
        }
    }
}

impl From<EnrollmentError> for ControlError {
    fn from(error: EnrollmentError) -> Self {
        match error {
            EnrollmentError::Control(error) => error,
            EnrollmentError::Corrupt => ControlError::CorruptMetadata,
            EnrollmentError::Revoked => ControlError::Revoked,
            EnrollmentError::UnknownPeer
            | EnrollmentError::WrongRole
            | EnrollmentError::NotCurrent
            | EnrollmentError::NotBound => ControlError::NotFound,
        }
    }
}

impl fmt::Display for EnrollmentError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Control(error) => write!(formatter, "enrollment control failure: {error}"),
            Self::UnknownPeer => formatter.write_str("enrollment peer is not configured"),
            Self::WrongRole => formatter.write_str("enrollment peer role is not a search node"),
            Self::Revoked => formatter.write_str("enrollment principal is revoked"),
            Self::NotCurrent => formatter.write_str("enrollment binding is not currently admitted"),
            Self::NotBound => formatter.write_str("enrollment binding does not exist"),
            Self::Corrupt => formatter.write_str("enrollment state is corrupt"),
        }
    }
}

impl std::error::Error for EnrollmentError {}
