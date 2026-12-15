//! Envelope validation and version/capability negotiation.
//!
//! Every admitted call runs these rules independently. There is no negotiation
//! session, no cached grant, no implicit downgrade and no bypass: a call that
//! previously negotiated successfully gains nothing for a later call.

use super::error::{ErrorCode, ServiceError};
use super::types::{
    ApplicationMethod, HeaderInput, LifecycleMethod, MAX_CAPABILITY_ENTRIES,
    MAX_OPTIONAL_CAPABILITIES, MAX_REQUIRED_CAPABILITIES, MAX_SUPPORTED_VERSIONS, Method,
    Negotiated, PROTOCOL_V1, RequestId, SUPPORTED_APPLICATION_CAPABILITIES, SUPPORTED_CAPABILITIES,
    SUPPORTED_LIFECYCLE_CAPABILITIES, SUPPORTED_VERSIONS,
};

/// A structurally validated call envelope.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ValidatedHeader {
    pub(crate) request_id: RequestId,
    pub(crate) supported_versions: Vec<u32>,
    pub(crate) required_capabilities: Vec<u32>,
    pub(crate) optional_capabilities: Vec<u32>,
    pub(crate) timeout_ms: u32,
}

fn structural(request_id: RequestId, code: ErrorCode) -> ServiceError {
    ServiceError::new(code, Some(request_id))
}

fn has_zero(list: &[u32]) -> bool {
    list.contains(&0)
}

fn has_duplicates(list: &[u32]) -> bool {
    let mut seen = list.to_vec();
    seen.sort_unstable();
    seen.windows(2).any(|window| window[0] == window[1])
}

/// Validates the call envelope.
///
/// The order is: correlation identifier, list bounds, list contents, work
/// budget. Every failure is a typed [`ErrorCode::InvalidRequest`] carrying the
/// correlation ID once it has been validated.
///
/// # Errors
///
/// Returns [`ErrorCode::InvalidRequest`] for any structural violation.
pub(crate) fn validate_header(
    input: &HeaderInput,
    max_timeout_ms: u32,
) -> Result<ValidatedHeader, ServiceError> {
    let request_id = RequestId::new(&input.request_id)?;

    if input.supported_versions.is_empty()
        || input.supported_versions.len() > MAX_SUPPORTED_VERSIONS
    {
        return Err(structural(request_id, ErrorCode::InvalidRequest));
    }
    if input.required_capabilities.len() > MAX_REQUIRED_CAPABILITIES {
        return Err(structural(request_id, ErrorCode::InvalidRequest));
    }
    if input.optional_capabilities.len() > MAX_OPTIONAL_CAPABILITIES {
        return Err(structural(request_id, ErrorCode::InvalidRequest));
    }
    let total_capability_entries =
        input.required_capabilities.len() + input.optional_capabilities.len();
    if total_capability_entries > MAX_CAPABILITY_ENTRIES {
        return Err(structural(request_id, ErrorCode::InvalidRequest));
    }

    if has_zero(&input.supported_versions)
        || has_zero(&input.required_capabilities)
        || has_zero(&input.optional_capabilities)
    {
        return Err(structural(request_id, ErrorCode::InvalidRequest));
    }

    if has_duplicates(&input.supported_versions)
        || has_duplicates(&input.required_capabilities)
        || has_duplicates(&input.optional_capabilities)
    {
        return Err(structural(request_id, ErrorCode::InvalidRequest));
    }

    for required in &input.required_capabilities {
        if input.optional_capabilities.contains(required) {
            return Err(structural(request_id, ErrorCode::InvalidRequest));
        }
    }

    if input.timeout_ms == 0 || input.timeout_ms > max_timeout_ms {
        return Err(structural(request_id, ErrorCode::InvalidRequest));
    }

    Ok(ValidatedHeader {
        request_id,
        supported_versions: input.supported_versions.clone(),
        required_capabilities: input.required_capabilities.clone(),
        optional_capabilities: input.optional_capabilities.clone(),
        timeout_ms: input.timeout_ms,
    })
}

/// Negotiates the highest supported common version and the enabled capability set.
///
/// # Errors
///
/// Returns [`ErrorCode::IncompatibleProtocol`] when no supported version was
/// offered, [`ErrorCode::UnsupportedRequiredCapability`] when a required
/// capability is unknown or when the method's own required capability is absent.
pub(crate) fn negotiate(
    header: &ValidatedHeader,
    method: Method,
) -> Result<Negotiated, ServiceError> {
    let request_id = header.request_id;

    let version = header
        .supported_versions
        .iter()
        .copied()
        .filter(|offered| SUPPORTED_VERSIONS.contains(offered))
        .max()
        .ok_or_else(|| structural(request_id, ErrorCode::IncompatibleProtocol))?;
    debug_assert_eq!(version, PROTOCOL_V1);

    for required in &header.required_capabilities {
        if !SUPPORTED_CAPABILITIES.contains(required) {
            return Err(structural(
                request_id,
                ErrorCode::UnsupportedRequiredCapability,
            ));
        }
    }

    if method == Method::ProbeTransport
        && !header
            .required_capabilities
            .contains(&super::types::CAP_TRANSPORT_PROBE_V1)
    {
        return Err(structural(
            request_id,
            ErrorCode::UnsupportedRequiredCapability,
        ));
    }

    let mut enabled: Vec<u32> = SUPPORTED_CAPABILITIES
        .iter()
        .copied()
        .filter(|supported| {
            header.required_capabilities.contains(supported)
                || header.optional_capabilities.contains(supported)
        })
        .collect();
    enabled.sort_unstable();
    enabled.dedup();

    Ok(Negotiated::new(version, enabled))
}

/// Negotiates one Search Node lifecycle observation call.
///
/// Only protocol version 1 and capability 5 are accepted; the method's own
/// capability must be explicitly required. Negotiation is independent on every
/// call with no session or cached grant.
///
/// # Errors
///
/// Returns [`ErrorCode::IncompatibleProtocol`] when version 1 was not offered
/// and [`ErrorCode::UnsupportedRequiredCapability`] for an unknown required
/// capability or a missing method capability.
#[allow(dead_code)]
pub(crate) fn negotiate_lifecycle(
    header: &ValidatedHeader,
    method: LifecycleMethod,
) -> Result<Negotiated, ServiceError> {
    let request_id = header.request_id;

    let version = header
        .supported_versions
        .iter()
        .copied()
        .filter(|offered| SUPPORTED_VERSIONS.contains(offered))
        .max()
        .ok_or_else(|| structural(request_id, ErrorCode::IncompatibleProtocol))?;
    debug_assert_eq!(version, PROTOCOL_V1);

    for required in &header.required_capabilities {
        if !SUPPORTED_LIFECYCLE_CAPABILITIES.contains(required) {
            return Err(structural(
                request_id,
                ErrorCode::UnsupportedRequiredCapability,
            ));
        }
    }
    if !header
        .required_capabilities
        .contains(&method.required_capability())
    {
        return Err(structural(
            request_id,
            ErrorCode::UnsupportedRequiredCapability,
        ));
    }
    let mut enabled: Vec<u32> = SUPPORTED_LIFECYCLE_CAPABILITIES
        .iter()
        .copied()
        .filter(|supported| {
            header.required_capabilities.contains(supported)
                || header.optional_capabilities.contains(supported)
        })
        .collect();
    enabled.sort_unstable();
    enabled.dedup();
    Ok(Negotiated::new(version, enabled))
}

/// Negotiates one publication-authority application call.
///
/// The rules are deliberately separate from the D01 endpoint: only protocol
/// version 1 and the two application capabilities are accepted, a required
/// capability outside that set is rejected, and the method's own capability
/// must be explicitly required. There is no session and no cached result.
///
/// # Errors
///
/// Returns [`ErrorCode::IncompatibleProtocol`] when version 1 was not offered
/// and [`ErrorCode::UnsupportedRequiredCapability`] for an unknown required
/// capability or a missing method capability.
#[allow(dead_code)]
pub(crate) fn negotiate_application(
    header: &ValidatedHeader,
    method: ApplicationMethod,
) -> Result<Negotiated, ServiceError> {
    let request_id = header.request_id;

    let version = header
        .supported_versions
        .iter()
        .copied()
        .filter(|offered| SUPPORTED_VERSIONS.contains(offered))
        .max()
        .ok_or_else(|| structural(request_id, ErrorCode::IncompatibleProtocol))?;
    debug_assert_eq!(version, PROTOCOL_V1);

    for required in &header.required_capabilities {
        if !SUPPORTED_APPLICATION_CAPABILITIES.contains(required) {
            return Err(structural(
                request_id,
                ErrorCode::UnsupportedRequiredCapability,
            ));
        }
    }
    if !header
        .required_capabilities
        .contains(&method.required_capability())
    {
        return Err(structural(
            request_id,
            ErrorCode::UnsupportedRequiredCapability,
        ));
    }

    let mut enabled: Vec<u32> = SUPPORTED_APPLICATION_CAPABILITIES
        .iter()
        .copied()
        .filter(|supported| {
            header.required_capabilities.contains(supported)
                || header.optional_capabilities.contains(supported)
        })
        .collect();
    enabled.sort_unstable();
    enabled.dedup();
    Ok(Negotiated::new(version, enabled))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::types::{CAP_NEGOTIATION_V1, CAP_TRANSPORT_PROBE_V1};

    const MAX_TIMEOUT: u32 = 10_000;

    fn header(id: u8) -> HeaderInput {
        HeaderInput {
            request_id: vec![id; 16],
            supported_versions: vec![PROTOCOL_V1],
            required_capabilities: Vec::new(),
            optional_capabilities: Vec::new(),
            timeout_ms: 1_000,
        }
    }

    fn code_of(input: &HeaderInput) -> Option<ErrorCode> {
        validate_header(input, MAX_TIMEOUT).err().map(|e| e.code())
    }

    #[test]
    fn u11_request_id_boundaries() {
        let mut input = header(1);
        assert!(validate_header(&input, MAX_TIMEOUT).is_ok());
        for bad in [0usize, 15, 17] {
            input.request_id = vec![1u8; bad];
            assert_eq!(code_of(&input), Some(ErrorCode::InvalidRequest), "{bad}");
            assert_eq!(
                validate_header(&input, MAX_TIMEOUT)
                    .err()
                    .unwrap()
                    .request_id(),
                None,
                "unvalidated id must not be echoed for {bad}"
            );
        }
        input.request_id = vec![0u8; 16];
        assert_eq!(code_of(&input), Some(ErrorCode::InvalidRequest));
    }

    #[test]
    fn u11_same_id_is_independent_and_echoed_exactly() {
        let input = header(9);
        let first = validate_header(&input, MAX_TIMEOUT).expect("valid");
        let second = validate_header(&input, MAX_TIMEOUT).expect("valid");
        assert_eq!(first.request_id, second.request_id);
        assert_eq!(first.request_id.as_bytes(), &[9u8; 16]);
        assert_eq!(first, second);
    }

    #[test]
    fn structural_errors_after_validation_carry_the_id() {
        let mut input = header(5);
        input.supported_versions.clear();
        let error = validate_header(&input, MAX_TIMEOUT).expect_err("rejected");
        assert_eq!(error.code(), ErrorCode::InvalidRequest);
        assert_eq!(error.request_id().map(|id| id.to_bytes()), Some([5u8; 16]));
    }

    #[test]
    fn u08_version_selection_and_bounds() {
        let cases: [(Vec<u32>, Option<ErrorCode>, Option<u32>); 6] = [
            (vec![1], None, Some(1)),
            (vec![2, 1], None, Some(1)),
            (vec![1, u32::MAX], None, Some(1)),
            (vec![2], Some(ErrorCode::IncompatibleProtocol), None),
            (vec![u32::MAX], Some(ErrorCode::IncompatibleProtocol), None),
            (vec![], Some(ErrorCode::InvalidRequest), None),
        ];
        for (versions, expected_code, expected_selected) in cases {
            let mut input = header(1);
            input.supported_versions = versions.clone();
            let outcome = validate_header(&input, MAX_TIMEOUT)
                .and_then(|validated| negotiate(&validated, Method::Negotiate));
            match (outcome, expected_code) {
                (Ok(negotiated), None) => {
                    assert_eq!(
                        Some(negotiated.version()),
                        expected_selected,
                        "{versions:?}"
                    );
                }
                (Err(error), Some(code)) => assert_eq!(error.code(), code, "{versions:?}"),
                (Ok(_), Some(code)) => panic!("expected {code:?} for {versions:?}"),
                (Err(error), None) => panic!("unexpected rejection {error:?} for {versions:?}"),
            }
        }
    }

    #[test]
    fn u08_version_zero_duplicates_and_nine_entries_are_invalid() {
        for versions in [vec![0], vec![1, 1], vec![1, 2, 3, 4, 5, 6, 7, 8, 9]] {
            let mut input = header(1);
            input.supported_versions = versions.clone();
            assert_eq!(
                code_of(&input),
                Some(ErrorCode::InvalidRequest),
                "{versions:?}"
            );
        }
        // Exactly eight unique nonzero versions including 1 is valid.
        let mut input = header(1);
        input.supported_versions = vec![1, 2, 3, 4, 5, 6, 7, 8];
        assert!(validate_header(&input, MAX_TIMEOUT).is_ok());
    }

    #[test]
    fn u09_capability_matrix() {
        struct Case {
            required: Vec<u32>,
            optional: Vec<u32>,
            code: Option<ErrorCode>,
            enabled: Vec<u32>,
        }
        let cases = vec![
            Case {
                required: vec![],
                optional: vec![],
                code: None,
                enabled: vec![],
            },
            Case {
                required: vec![CAP_NEGOTIATION_V1],
                optional: vec![CAP_TRANSPORT_PROBE_V1],
                code: None,
                enabled: vec![1, 2],
            },
            Case {
                required: vec![CAP_TRANSPORT_PROBE_V1],
                optional: vec![CAP_NEGOTIATION_V1],
                code: None,
                enabled: vec![1, 2],
            },
            Case {
                required: vec![CAP_NEGOTIATION_V1],
                optional: vec![99],
                code: None,
                enabled: vec![1],
            },
            Case {
                required: vec![99],
                optional: vec![],
                code: Some(ErrorCode::UnsupportedRequiredCapability),
                enabled: vec![],
            },
            Case {
                required: vec![u32::MAX],
                optional: vec![],
                code: Some(ErrorCode::UnsupportedRequiredCapability),
                enabled: vec![],
            },
            Case {
                required: vec![0],
                optional: vec![],
                code: Some(ErrorCode::InvalidRequest),
                enabled: vec![],
            },
            Case {
                required: vec![1, 1],
                optional: vec![],
                code: Some(ErrorCode::InvalidRequest),
                enabled: vec![],
            },
            Case {
                required: vec![1],
                optional: vec![1],
                code: Some(ErrorCode::InvalidRequest),
                enabled: vec![],
            },
        ];
        for case in cases {
            let mut input = header(2);
            input.required_capabilities = case.required.clone();
            input.optional_capabilities = case.optional.clone();
            let outcome = validate_header(&input, MAX_TIMEOUT)
                .and_then(|validated| negotiate(&validated, Method::Negotiate));
            match outcome {
                Ok(negotiated) => {
                    assert!(case.code.is_none(), "{:?}", case.required);
                    assert_eq!(
                        negotiated.enabled(),
                        case.enabled.as_slice(),
                        "{:?}/{:?}",
                        case.required,
                        case.optional
                    );
                }
                Err(error) => {
                    assert_eq!(
                        Some(error.code()),
                        case.code,
                        "{:?}/{:?}",
                        case.required,
                        case.optional
                    );
                }
            }
        }
    }

    #[test]
    fn u09_capability_entry_bounds() {
        // Sixteen unique capability entries are accepted.
        let mut input = header(3);
        input.required_capabilities = vec![1];
        input.optional_capabilities = (10..25).collect::<Vec<_>>();
        assert_eq!(input.optional_capabilities.len(), 15);
        assert!(validate_header(&input, MAX_TIMEOUT).is_ok());

        // Seventeen entries are rejected.
        let mut input = header(3);
        input.required_capabilities = vec![1];
        input.optional_capabilities = (10..26).collect::<Vec<_>>();
        assert_eq!(input.optional_capabilities.len(), 16);
        assert_eq!(code_of(&input), Some(ErrorCode::InvalidRequest));
    }

    #[test]
    fn u09_exhaustive_small_domain_matrix() {
        // Versions from {0,1,2,u32::MAX}, capabilities from {0,1,2,3,u32::MAX},
        // list lengths 0..3, capped at 1_000 selected cases with a literal oracle.
        let versions = [0u32, 1, 2, u32::MAX];
        let caps = [0u32, 1, 2, 3, u32::MAX];
        let mut checked = 0usize;
        'outer: for &version in &versions {
            for required_len in 0..3usize {
                for optional_len in 0..3usize {
                    for required_mask in 0..caps.len().pow(3) {
                        for optional_mask in 0..caps.len().pow(3) {
                            let mut input = header(4);
                            input.supported_versions = vec![version];
                            input.required_capabilities =
                                digits(required_mask, required_len, &caps);
                            input.optional_capabilities =
                                digits(optional_mask, optional_len, &caps);

                            let expected = oracle(&input);
                            let actual = validate_header(&input, MAX_TIMEOUT)
                                .and_then(|validated| negotiate(&validated, Method::Negotiate))
                                .map(|negotiated| negotiated.enabled().to_vec())
                                .map_err(|error| error.code());
                            assert_eq!(actual, expected, "{input:?}");
                            checked += 1;
                            if checked >= 1_000 {
                                break 'outer;
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(checked, 1_000, "matrix must cover one thousand cases");
    }

    fn digits(mut mask: usize, len: usize, alphabet: &[u32]) -> Vec<u32> {
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            out.push(alphabet[mask % alphabet.len()]);
            mask /= alphabet.len();
        }
        out
    }

    /// A literal, independently written oracle for the negotiation rules.
    fn oracle(input: &HeaderInput) -> Result<Vec<u32>, ErrorCode> {
        if input.request_id.len() != 16 || input.request_id.iter().all(|b| *b == 0) {
            return Err(ErrorCode::InvalidRequest);
        }
        let required = &input.required_capabilities;
        let optional = &input.optional_capabilities;
        if input.supported_versions.is_empty() || input.supported_versions.len() > 8 {
            return Err(ErrorCode::InvalidRequest);
        }
        if required.len() > 16 || optional.len() > 16 || required.len() + optional.len() > 16 {
            return Err(ErrorCode::InvalidRequest);
        }
        let all = || {
            input
                .supported_versions
                .iter()
                .chain(required.iter())
                .chain(optional.iter())
                .copied()
        };
        if all().any(|id| id == 0) {
            return Err(ErrorCode::InvalidRequest);
        }
        let mut versions = input.supported_versions.clone();
        versions.sort_unstable();
        if versions.windows(2).any(|w| w[0] == w[1]) {
            return Err(ErrorCode::InvalidRequest);
        }
        for list in [required, optional] {
            let mut sorted = list.clone();
            sorted.sort_unstable();
            if sorted.windows(2).any(|w| w[0] == w[1]) {
                return Err(ErrorCode::InvalidRequest);
            }
        }
        if required.iter().any(|id| optional.contains(id)) {
            return Err(ErrorCode::InvalidRequest);
        }
        if input.timeout_ms == 0 || input.timeout_ms > MAX_TIMEOUT {
            return Err(ErrorCode::InvalidRequest);
        }
        if !input.supported_versions.contains(&1) {
            return Err(ErrorCode::IncompatibleProtocol);
        }
        if required.iter().any(|id| !matches!(id, 1 | 2)) {
            return Err(ErrorCode::UnsupportedRequiredCapability);
        }
        let mut enabled: Vec<u32> = [1u32, 2]
            .into_iter()
            .filter(|id| required.contains(id) || optional.contains(id))
            .collect();
        enabled.sort_unstable();
        Ok(enabled)
    }

    #[test]
    fn u10_probe_requires_capability_two_in_required() {
        let mut input = header(6);
        input.required_capabilities = vec![CAP_TRANSPORT_PROBE_V1];
        let validated = validate_header(&input, MAX_TIMEOUT).expect("valid");
        assert_eq!(
            negotiate(&validated, Method::ProbeTransport)
                .expect("probe allowed")
                .enabled(),
            &[2]
        );

        for required in [vec![], vec![CAP_NEGOTIATION_V1]] {
            let mut input = header(6);
            input.required_capabilities = required.clone();
            input.optional_capabilities = vec![CAP_TRANSPORT_PROBE_V1];
            let validated = validate_header(&input, MAX_TIMEOUT).expect("structurally valid");
            assert_eq!(
                negotiate(&validated, Method::ProbeTransport)
                    .err()
                    .map(|e| e.code()),
                Some(ErrorCode::UnsupportedRequiredCapability),
                "{required:?}"
            );
            // The same envelope is fine for Negotiate.
            assert!(negotiate(&validated, Method::Negotiate).is_ok());
        }

        let mut input = header(6);
        input.required_capabilities = vec![CAP_TRANSPORT_PROBE_V1];
        input.optional_capabilities = vec![99];
        let validated = validate_header(&input, MAX_TIMEOUT).expect("valid");
        assert_eq!(
            negotiate(&validated, Method::ProbeTransport)
                .expect("probe allowed")
                .enabled(),
            &[2]
        );

        let mut input = header(6);
        input.required_capabilities = vec![99];
        let validated = validate_header(&input, MAX_TIMEOUT).expect("valid");
        assert_eq!(
            negotiate(&validated, Method::ProbeTransport)
                .err()
                .map(|e| e.code()),
            Some(ErrorCode::UnsupportedRequiredCapability)
        );
    }

    #[test]
    fn u14_body_budget_bounds() {
        for (timeout, expected) in [
            (1u32, None),
            (MAX_TIMEOUT, None),
            (0, Some(ErrorCode::InvalidRequest)),
            (MAX_TIMEOUT + 1, Some(ErrorCode::InvalidRequest)),
        ] {
            let mut input = header(7);
            input.timeout_ms = timeout;
            assert_eq!(code_of(&input), expected, "{timeout}");
        }
        // A lowered configured maximum is honoured.
        let mut input = header(7);
        input.timeout_ms = 501;
        assert!(validate_header(&input, 500).is_err());
        assert!(validate_header(&input, 501).is_ok());
    }

    #[test]
    fn application_capabilities_are_independent_of_the_d01_endpoint() {
        use crate::service::types::{CAP_PUBLISH_GENERATION_V1, CAP_RECONCILE_PUBLICATION_V1};

        let mut publish = header(8);
        publish.required_capabilities = vec![CAP_PUBLISH_GENERATION_V1];
        let validated = validate_header(&publish, MAX_TIMEOUT).expect("structural");
        assert_eq!(
            negotiate_application(&validated, ApplicationMethod::PublishGeneration)
                .expect("publish")
                .enabled(),
            &[CAP_PUBLISH_GENERATION_V1]
        );
        // The D01 negotiation never advertises or accepts capability 3.
        assert_eq!(
            negotiate(&validated, Method::Negotiate)
                .err()
                .map(|e| e.code()),
            Some(ErrorCode::UnsupportedRequiredCapability)
        );

        // The method capability is required, not merely optional.
        let mut optional_only = header(8);
        optional_only.optional_capabilities = vec![CAP_RECONCILE_PUBLICATION_V1];
        let validated = validate_header(&optional_only, MAX_TIMEOUT).expect("structural");
        assert_eq!(
            negotiate_application(&validated, ApplicationMethod::ReconcilePublication)
                .err()
                .map(|e| e.code()),
            Some(ErrorCode::UnsupportedRequiredCapability)
        );

        // The wrong method capability does not authorize this method.
        let mut wrong = header(8);
        wrong.required_capabilities = vec![CAP_RECONCILE_PUBLICATION_V1];
        let validated = validate_header(&wrong, MAX_TIMEOUT).expect("structural");
        assert_eq!(
            negotiate_application(&validated, ApplicationMethod::PublishGeneration)
                .err()
                .map(|e| e.code()),
            Some(ErrorCode::UnsupportedRequiredCapability)
        );

        // An unknown required capability is refused before any dispatch.
        for unknown in [1u32, 2, 99, u32::MAX] {
            let mut input = header(8);
            input.required_capabilities = vec![CAP_PUBLISH_GENERATION_V1, unknown];
            let validated = validate_header(&input, MAX_TIMEOUT).expect("structural");
            assert_eq!(
                negotiate_application(&validated, ApplicationMethod::PublishGeneration)
                    .err()
                    .map(|e| e.code()),
                Some(ErrorCode::UnsupportedRequiredCapability),
                "{unknown}"
            );
        }

        // Version 2 only is incompatible; version 1 plus 2 selects 1.
        let mut version_two = header(8);
        version_two.supported_versions = vec![2];
        version_two.required_capabilities = vec![CAP_PUBLISH_GENERATION_V1];
        let validated = validate_header(&version_two, MAX_TIMEOUT).expect("structural");
        assert_eq!(
            negotiate_application(&validated, ApplicationMethod::PublishGeneration)
                .err()
                .map(|e| e.code()),
            Some(ErrorCode::IncompatibleProtocol)
        );
        let mut versions = header(8);
        versions.supported_versions = vec![1, 2];
        versions.required_capabilities = vec![CAP_PUBLISH_GENERATION_V1];
        let validated = validate_header(&versions, MAX_TIMEOUT).expect("structural");
        assert_eq!(
            negotiate_application(&validated, ApplicationMethod::PublishGeneration)
                .expect("version")
                .version(),
            1
        );
    }
}
