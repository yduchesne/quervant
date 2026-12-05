//! Stable typed service errors.
//!
//! This module is transport-neutral: it defines the D01 error codes and their
//! fixed human-readable messages. The mapping to gRPC status codes lives in
//! `crate::rpc::codec`, which is the single authoritative boundary.

use std::fmt;

use super::types::RequestId;

/// Stable D01 error codes.
///
/// Later packages add new codes with reviewed mappings; the numeric values are
/// part of the internal wire contract and must not be renumbered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum ErrorCode {
    /// A request envelope, body, timeout or shape is structurally invalid.
    InvalidRequest = 1,
    /// No trusted, enrolled caller identity is available.
    Unauthenticated = 2,
    /// The authenticated caller role may not invoke this method.
    Forbidden = 3,
    /// No common protocol version exists.
    IncompatibleProtocol = 4,
    /// A required capability is not implemented by this server.
    UnsupportedRequiredCapability = 5,
    /// A configured work or shape budget would be exceeded.
    ResourceExhausted = 6,
    /// The application work deadline elapsed.
    DeadlineExceeded = 7,
    /// The call, stream or service was cancelled.
    Cancelled = 8,
    /// The service is shutting down or otherwise cannot accept work.
    Unavailable = 9,
    /// An internal invariant was violated.
    Internal = 10,
    /// The requested operation is not implemented by D01.
    UnsupportedOperation = 11,
    /// A stream did not deliver its required terminal sequence.
    IncompleteStream = 12,
}

impl ErrorCode {
    /// Returns the stable numeric wire value.
    #[must_use]
    pub const fn as_u32(self) -> u32 {
        self as u32
    }

    /// Returns the code for a wire value, or `None` when the value is not a D01 code.
    #[must_use]
    pub const fn from_u32(value: u32) -> Option<Self> {
        Some(match value {
            1 => Self::InvalidRequest,
            2 => Self::Unauthenticated,
            3 => Self::Forbidden,
            4 => Self::IncompatibleProtocol,
            5 => Self::UnsupportedRequiredCapability,
            6 => Self::ResourceExhausted,
            7 => Self::DeadlineExceeded,
            8 => Self::Cancelled,
            9 => Self::Unavailable,
            10 => Self::Internal,
            11 => Self::UnsupportedOperation,
            12 => Self::IncompleteStream,
            _ => return None,
        })
    }

    /// Returns the fixed short ASCII message associated with this code.
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::InvalidRequest => "invalid request",
            Self::Unauthenticated => "authentication required",
            Self::Forbidden => "operation forbidden",
            Self::IncompatibleProtocol => "incompatible protocol",
            Self::UnsupportedRequiredCapability => "unsupported required capability",
            Self::ResourceExhausted => "resource limit exceeded",
            Self::DeadlineExceeded => "deadline exceeded",
            Self::Cancelled => "request cancelled",
            Self::Unavailable => "service unavailable",
            Self::Internal => "internal error",
            Self::UnsupportedOperation => "unsupported operation",
            Self::IncompleteStream => "incomplete stream",
        }
    }
}

/// A typed service failure.
///
/// The error carries only a stable code and, once validated, the correlation ID
/// of the affected request. It never carries caller-supplied text, transport
/// details, certificate material, principal identifiers or other secrets.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ServiceError {
    code: ErrorCode,
    request_id: Option<RequestId>,
}

impl ServiceError {
    /// Creates an error for `code`, optionally carrying a validated correlation ID.
    #[must_use]
    pub(crate) fn new(code: ErrorCode, request_id: Option<RequestId>) -> Self {
        Self { code, request_id }
    }

    /// Creates an error that occurs before any correlation ID has been validated.
    #[must_use]
    pub(crate) fn early(code: ErrorCode) -> Self {
        Self {
            code,
            request_id: None,
        }
    }

    /// Creates an `InvalidRequest` error without a validated correlation ID.
    #[must_use]
    pub(crate) fn invalid_request() -> Self {
        Self::early(ErrorCode::InvalidRequest)
    }

    /// Returns the stable error code.
    #[must_use]
    pub const fn code(&self) -> ErrorCode {
        self.code
    }

    /// Returns the validated correlation ID, when one was available.
    #[must_use]
    pub fn request_id(&self) -> Option<RequestId> {
        self.request_id
    }
}

impl fmt::Display for ServiceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.code.message())
    }
}

impl std::error::Error for ServiceError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_codes_have_stable_values_and_messages() {
        let expected = [
            (1, ErrorCode::InvalidRequest, "invalid request"),
            (2, ErrorCode::Unauthenticated, "authentication required"),
            (3, ErrorCode::Forbidden, "operation forbidden"),
            (4, ErrorCode::IncompatibleProtocol, "incompatible protocol"),
            (
                5,
                ErrorCode::UnsupportedRequiredCapability,
                "unsupported required capability",
            ),
            (6, ErrorCode::ResourceExhausted, "resource limit exceeded"),
            (7, ErrorCode::DeadlineExceeded, "deadline exceeded"),
            (8, ErrorCode::Cancelled, "request cancelled"),
            (9, ErrorCode::Unavailable, "service unavailable"),
            (10, ErrorCode::Internal, "internal error"),
            (11, ErrorCode::UnsupportedOperation, "unsupported operation"),
            (12, ErrorCode::IncompleteStream, "incomplete stream"),
        ];
        for (value, code, message) in expected {
            assert_eq!(code.as_u32(), value, "numeric value of {code:?}");
            assert_eq!(ErrorCode::from_u32(value), Some(code));
            assert_eq!(code.message(), message);
            assert_eq!(ServiceError::new(code, None).to_string(), message);
        }
    }

    #[test]
    fn zero_and_unknown_codes_are_invalid() {
        assert_eq!(ErrorCode::from_u32(0), None);
        assert_eq!(ErrorCode::from_u32(13), None);
        assert_eq!(ErrorCode::from_u32(u32::MAX), None);
    }

    #[test]
    fn display_is_fixed_ascii_and_carries_no_extra_data() {
        let id = RequestId::new(&[0xab; 16]).expect("valid id");
        let error = ServiceError::new(ErrorCode::Forbidden, Some(id));
        assert_eq!(error.to_string(), "operation forbidden");
        assert_eq!(error.code(), ErrorCode::Forbidden);
        assert_eq!(error.request_id(), Some(id));
        let rendered = format!("{error:?}");
        assert!(rendered.contains("Forbidden"));
        // The correlation id is a validated, non-secret value and may appear.
        assert!(rendered.contains(&id.to_hex()));
    }

    #[test]
    fn early_errors_carry_no_request_id() {
        assert_eq!(ServiceError::invalid_request().request_id(), None);
        let id = RequestId::new(&[7u8; 16]).expect("valid id");
        let error = ServiceError::new(ErrorCode::Forbidden, Some(id));
        assert_eq!(error.request_id(), Some(id));
    }
}
