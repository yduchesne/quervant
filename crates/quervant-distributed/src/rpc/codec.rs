//! The single authoritative mapping between domain types and wire types.
//!
//! Every protobuf field, every gRPC status and every bounded error-detail blob is
//! translated here and nowhere else. Neither the domain service layer nor the
//! client wrapper interprets raw peer messages, status strings or certificate
//! data.

use prost::Message;

use crate::service::{
    CAP_TRANSPORT_PROBE_V1, ErrorCode, HeaderInput, MAX_MESSAGE_BYTES, Method, NegotiationResult,
    ProbeEvent, ProbeInput, RequestId, ServiceError, ServiceRole, TransportLimits,
};

use super::client::{CallError, ProtocolViolation, TransportFailure};
use super::wire;

/// Maximum accepted length of a received gRPC status detail blob.
pub(crate) const MAX_ERROR_DETAIL_BYTES: usize = 64;

/// Maximum number of advertised capabilities accepted from a peer.
pub(crate) const MAX_ADVERTISED_CAPABILITIES: usize = 16;

/// Maps a domain error code to its gRPC status code.
pub(crate) fn grpc_code_for(code: ErrorCode) -> tonic::Code {
    match code {
        ErrorCode::InvalidRequest => tonic::Code::InvalidArgument,
        ErrorCode::Unauthenticated => tonic::Code::Unauthenticated,
        ErrorCode::Forbidden => tonic::Code::PermissionDenied,
        ErrorCode::IncompatibleProtocol | ErrorCode::UnsupportedRequiredCapability => {
            tonic::Code::FailedPrecondition
        }
        ErrorCode::ResourceExhausted => tonic::Code::ResourceExhausted,
        ErrorCode::DeadlineExceeded => tonic::Code::DeadlineExceeded,
        ErrorCode::Cancelled => tonic::Code::Cancelled,
        ErrorCode::Unavailable => tonic::Code::Unavailable,
        ErrorCode::Internal => tonic::Code::Internal,
        ErrorCode::UnsupportedOperation => tonic::Code::Unimplemented,
        ErrorCode::IncompleteStream => tonic::Code::DataLoss,
    }
}

/// Builds a gRPC status carrying the bounded internal error detail.
pub(crate) fn status_from_error(error: &ServiceError) -> tonic::Status {
    let detail = wire::ErrorDetail {
        code: error.code().as_u32(),
        request_id: error
            .request_id()
            .map(RequestId::to_bytes)
            .map(Vec::from)
            .unwrap_or_default(),
    };
    tonic::Status::with_details(
        grpc_code_for(error.code()),
        error.code().message(),
        detail.encode_to_vec().into(),
    )
}

/// Classifies a failed call from a received gRPC status.
///
/// Provenance is decided by a literal table, never by a guessed fallback:
///
/// * absent detail bytes -> a transport status failure (never a typed error);
/// * a bounded, decodable, known and consistent detail with an allowed
///   correlation id -> a verified `Remote` application error;
/// * everything else -> a `ProtocolViolation`.
///
/// `allow_early` is true only before a validated `Start`/reply envelope exists,
/// where the server may legitimately reject before any correlation id has been
/// validated (missing/duplicate `grpc-timeout`, malformed input before the
/// envelope, unauthenticated/forbidden before admission).
pub(crate) fn call_error_from_status(
    status: tonic::Status,
    expected: RequestId,
    allow_early: bool,
) -> CallError {
    let violation = CallError::ProtocolViolation(ProtocolViolation::Reply);
    let details = status.details();
    if details.is_empty() {
        return CallError::Transport(TransportFailure::Status(status.code()));
    }
    if details.len() > MAX_ERROR_DETAIL_BYTES {
        return violation;
    }
    let Ok(detail) = wire::ErrorDetail::decode(details) else {
        return violation;
    };
    let Some(code) = ErrorCode::from_u32(detail.code) else {
        return violation;
    };
    if grpc_code_for(code) != status.code() {
        return violation;
    }

    // `IncompleteStream` is a client-local transcript code: a peer must never be
    // able to present it as a verified remote result.
    if code == ErrorCode::IncompleteStream {
        return violation;
    }

    let correlation = if detail.request_id.is_empty() {
        None
    } else {
        match RequestId::new(&detail.request_id) {
            Ok(id) if id == expected => Some(id),
            _ => return violation,
        }
    };

    match code {
        // A pre-envelope invalid request may arrive without correlation.
        ErrorCode::InvalidRequest => match correlation {
            Some(id) => CallError::Remote(ServiceError::new(code, Some(id))),
            None if allow_early => CallError::Remote(ServiceError::new(code, None)),
            None => violation,
        },
        // Authentication/authorization happen before envelope validation.
        ErrorCode::Unauthenticated | ErrorCode::Forbidden => match correlation {
            None if allow_early => CallError::Remote(ServiceError::new(code, None)),
            _ => violation,
        },
        // Every post-envelope typed error must carry the exact correlation id.
        _ => match correlation {
            Some(id) => CallError::Remote(ServiceError::new(code, Some(id))),
            None => violation,
        },
    }
}

/// Converts a decoded call envelope into its unvalidated domain form.
pub(crate) fn header_from_wire(header: wire::CallHeader) -> HeaderInput {
    HeaderInput {
        request_id: header.request_id,
        supported_versions: header.supported_versions,
        required_capabilities: header.required_capabilities,
        optional_capabilities: header.optional_capabilities,
        timeout_ms: header.timeout_ms,
    }
}

/// Converts an unvalidated domain envelope into its wire form.
pub(crate) fn header_to_wire(header: &HeaderInput) -> wire::CallHeader {
    wire::CallHeader {
        request_id: header.request_id.clone(),
        supported_versions: header.supported_versions.clone(),
        required_capabilities: header.required_capabilities.clone(),
        optional_capabilities: header.optional_capabilities.clone(),
        timeout_ms: header.timeout_ms,
    }
}

/// Converts a decoded probe request body into its unvalidated domain form.
pub(crate) fn probe_input_from_wire(request: &wire::ProbeRequest) -> ProbeInput {
    ProbeInput {
        sample_count: request.sample_count,
        sample_bytes: request.sample_bytes,
        interval_ms: request.interval_ms,
    }
}

fn limits_to_wire(limits: TransportLimits) -> wire::TransportLimits {
    wire::TransportLimits {
        max_message_bytes: limits.max_message_bytes(),
        max_timeout_ms: limits.max_timeout_ms(),
        max_probe_samples: limits.max_probe_samples(),
        max_sample_bytes: limits.max_sample_bytes(),
        max_interval_ms: limits.max_interval_ms(),
        max_probe_payload_bytes: limits.max_probe_payload_bytes(),
    }
}

/// Converts a negotiation result into its wire form.
pub(crate) fn negotiation_to_wire(result: &NegotiationResult) -> wire::NegotiationReply {
    wire::NegotiationReply {
        request_id: result.request_id().to_bytes().to_vec(),
        selected_version: result.selected_version(),
        supported_capabilities: result.supported_capabilities().to_vec(),
        enabled_capabilities: result.enabled_capabilities().to_vec(),
        server_role: result.server_role().as_u32(),
        limits: Some(limits_to_wire(result.limits())),
    }
}

/// Converts a domain probe event into its wire frame.
pub(crate) fn frame_from_event(request_id: RequestId, event: ProbeEvent) -> wire::ProbeFrame {
    let bytes = request_id.to_bytes().to_vec();
    match event {
        ProbeEvent::Start {
            negotiated,
            sample_count,
            sample_bytes,
            interval_ms,
        } => wire::ProbeFrame {
            request_id: bytes,
            sequence: 0,
            event: Some(wire::probe_frame::Event::Start(wire::ProbeStart {
                negotiated: Some(negotiation_to_wire(&negotiated)),
                sample_count,
                sample_bytes,
                interval_ms,
            })),
        },
        ProbeEvent::Sample { sequence, data } => wire::ProbeFrame {
            request_id: bytes,
            sequence,
            event: Some(wire::probe_frame::Event::Sample(wire::ProbeSample { data })),
        },
        ProbeEvent::End {
            sequence,
            emitted_samples,
            payload_bytes,
        } => wire::ProbeFrame {
            request_id: bytes,
            sequence,
            event: Some(wire::probe_frame::Event::End(wire::ProbeEnd {
                emitted_samples,
                payload_bytes,
            })),
        },
    }
}

fn is_sorted_unique_nonzero(values: &[u32]) -> bool {
    values.iter().all(|value| *value != 0) && values.windows(2).all(|window| window[0] < window[1])
}

fn valid_limits(limits: &wire::TransportLimits) -> bool {
    // D01 hard bounds. The client never uses a peer reply to enlarge its own
    // limits; it only checks that the reply is internally plausible.
    limits.max_message_bytes == MAX_MESSAGE_BYTES as u32
        && (1..=crate::service::HARD_MAX_TIMEOUT_MS).contains(&limits.max_timeout_ms)
        && (1..=crate::service::MAX_PROBE_SAMPLES).contains(&limits.max_probe_samples)
        && (1..=crate::service::MAX_SAMPLE_BYTES).contains(&limits.max_sample_bytes)
        && limits.max_interval_ms <= crate::service::MAX_INTERVAL_MS
        && (1..=crate::service::MAX_PROBE_PAYLOAD_BYTES as u32)
            .contains(&limits.max_probe_payload_bytes)
}

/// Independently validates a negotiation reply against the values this client
/// actually requested.
///
/// This deliberately does not call the server's negotiation logic.
pub(crate) fn validate_negotiation_reply(
    reply: &wire::NegotiationReply,
    requested: &HeaderInput,
    expected: RequestId,
    method: Method,
) -> Result<NegotiationResult, CallError> {
    let violation = CallError::ProtocolViolation(ProtocolViolation::Reply);
    if reply.request_id.as_slice() != expected.as_bytes().as_slice() {
        return Err(violation);
    }
    if reply.selected_version != crate::service::PROTOCOL_V1
        || !requested
            .supported_versions
            .contains(&reply.selected_version)
    {
        return Err(violation);
    }
    let Some(role) = ServiceRole::from_u32(reply.server_role) else {
        return Err(violation);
    };
    if role != ServiceRole::SearchNode {
        return Err(violation);
    }
    let advertised = &reply.supported_capabilities;
    if advertised.is_empty()
        || advertised.len() > MAX_ADVERTISED_CAPABILITIES
        || !is_sorted_unique_nonzero(advertised)
    {
        return Err(violation);
    }
    if !advertised.contains(&crate::service::CAP_NEGOTIATION_V1) {
        return Err(violation);
    }
    let enabled = &reply.enabled_capabilities;
    if !is_sorted_unique_nonzero(enabled) {
        return Err(violation);
    }
    // Enabled must be exactly the requested-and-advertised intersection.
    let mut requested_caps: Vec<u32> = requested
        .required_capabilities
        .iter()
        .chain(requested.optional_capabilities.iter())
        .copied()
        .collect();
    requested_caps.sort_unstable();
    requested_caps.dedup();
    let expected_enabled: Vec<u32> = requested_caps
        .into_iter()
        .filter(|capability| advertised.contains(capability))
        .collect();
    if enabled != &expected_enabled {
        return Err(violation);
    }
    // Every required capability must be enabled.
    if requested
        .required_capabilities
        .iter()
        .any(|capability| !enabled.contains(capability))
    {
        return Err(violation);
    }
    // Never activate semantics this client does not implement.
    if enabled
        .iter()
        .any(|capability| !crate::service::SUPPORTED_CAPABILITIES.contains(capability))
    {
        return Err(violation);
    }
    let Some(limits) = &reply.limits else {
        return Err(violation);
    };
    if !valid_limits(limits) {
        return Err(violation);
    }
    // A successful reply must be able to host the body budget the client sent.
    // A smaller advertised limit contradicts the server contract, so reject
    // rather than clamp or enlarge.
    if requested.timeout_ms > limits.max_timeout_ms {
        return Err(violation);
    }
    // Method-specific requirement: a successful Probe transcript is only
    // plausible when capability 2 was explicitly *required* and is enabled.
    if method == Method::ProbeTransport
        && !(requested
            .required_capabilities
            .contains(&CAP_TRANSPORT_PROBE_V1)
            && enabled.contains(&CAP_TRANSPORT_PROBE_V1))
    {
        return Err(violation);
    }
    Ok(NegotiationResult::new(
        expected,
        reply.selected_version,
        advertised.clone(),
        enabled.clone(),
        role,
        TransportLimits::new(
            limits.max_message_bytes,
            limits.max_timeout_ms,
            limits.max_probe_samples,
            limits.max_sample_bytes,
            limits.max_interval_ms,
            limits.max_probe_payload_bytes,
        ),
    ))
}

/// Validates the request-id correlation of a received stream frame.
pub(crate) fn frame_matches(frame: &wire::ProbeFrame, expected: RequestId) -> bool {
    frame.request_id.as_slice() == expected.as_bytes().as_slice()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::{CAP_NEGOTIATION_V1, PROTOCOL_V1, ProbeSpec};

    const ID: [u8; 16] = [0x01; 16];

    fn id() -> RequestId {
        RequestId::new(&ID).expect("id")
    }

    fn valid_limits() -> wire::TransportLimits {
        wire::TransportLimits {
            max_message_bytes: 16_384,
            max_timeout_ms: 10_000,
            max_probe_samples: 128,
            max_sample_bytes: 8_192,
            max_interval_ms: 1_000,
            max_probe_payload_bytes: 1_048_576,
        }
    }

    fn valid_reply() -> wire::NegotiationReply {
        wire::NegotiationReply {
            request_id: ID.to_vec(),
            selected_version: 1,
            supported_capabilities: vec![1, 2],
            enabled_capabilities: vec![1, 2],
            server_role: 4,
            limits: Some(valid_limits()),
        }
    }

    fn header() -> HeaderInput {
        HeaderInput {
            request_id: ID.to_vec(),
            supported_versions: vec![2, 1],
            required_capabilities: vec![1],
            optional_capabilities: vec![2, 99],
            timeout_ms: 1_500,
        }
    }

    fn probe_header() -> HeaderInput {
        HeaderInput {
            request_id: ID.to_vec(),
            supported_versions: vec![1],
            required_capabilities: vec![2],
            optional_capabilities: vec![1],
            timeout_ms: 1_000,
        }
    }

    fn detail_status(code: ErrorCode, request_id: Vec<u8>) -> tonic::Status {
        let detail = wire::ErrorDetail {
            code: code.as_u32(),
            request_id,
        };
        tonic::Status::with_details(
            grpc_code_for(code),
            "ignored peer text",
            detail.encode_to_vec().into(),
        )
    }

    // ------------------------------------------------------- wire fixtures

    #[test]
    fn w01_call_header_literal_wire_bytes() {
        // Literal expected encoding, written independently of the encoder.
        let expected: Vec<u8> = vec![
            0x0a, 0x10, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
            0x01, 0x01, 0x01, 0x01, // request_id (16 x 0x01)
            0x12, 0x02, 0x01, 0x02, // supported_versions [1,2]
            0x1a, 0x01, 0x01, // required_capabilities [1]
            0x22, 0x01, 0x63, // optional_capabilities [99]
            0x28, 0xdc, 0x0b, // timeout_ms 1500
        ];
        let input = HeaderInput {
            request_id: vec![0x01; 16],
            supported_versions: vec![1, 2],
            required_capabilities: vec![1],
            optional_capabilities: vec![99],
            timeout_ms: 1_500,
        };
        let encoded = header_to_wire(&input).encode_to_vec();
        assert_eq!(encoded, expected);

        let decoded = wire::CallHeader::decode(expected.as_slice()).expect("decode");
        assert_eq!(header_from_wire(decoded), input);
    }

    #[test]
    fn w01_unknown_fields_and_numeric_ids_are_preserved_or_ignored() {
        let mut bytes = header_to_wire(&HeaderInput {
            request_id: vec![1u8; 16],
            supported_versions: vec![1],
            required_capabilities: vec![],
            optional_capabilities: vec![],
            timeout_ms: 10,
        })
        .encode_to_vec();
        bytes.extend_from_slice(&[0x78, 0x07]);
        let decoded = wire::CallHeader::decode(bytes.as_slice()).expect("decode");
        let input = header_from_wire(decoded);
        assert_eq!(input.request_id, vec![1u8; 16]);
        assert_eq!(input.timeout_ms, 10);

        let with_unknown = wire::CallHeader {
            request_id: vec![1u8; 16],
            supported_versions: vec![1],
            required_capabilities: vec![u32::MAX],
            optional_capabilities: vec![],
            timeout_ms: 10,
        };
        let round_trip = header_from_wire(
            wire::CallHeader::decode(with_unknown.encode_to_vec().as_slice()).unwrap(),
        );
        assert_eq!(round_trip.required_capabilities, vec![u32::MAX]);

        let unpacked: Vec<u8> = vec![0x12, 0x01, 0x01, 0x12, 0x01, 0x02];
        let decoded = wire::CallHeader::decode(unpacked.as_slice()).expect("decode");
        assert_eq!(decoded.supported_versions, vec![1, 2]);
    }

    #[test]
    fn w02_error_detail_literals() {
        let no_id: Vec<u8> = vec![0x08, 0x05];
        let decoded = wire::ErrorDetail::decode(no_id.as_slice()).expect("decode");
        assert_eq!(decoded.code, 5);
        assert!(decoded.request_id.is_empty());

        let mut with_id = vec![0x08, 0x05, 0x12, 0x10];
        with_id.extend_from_slice(&ID);
        let decoded = wire::ErrorDetail::decode(with_id.as_slice()).expect("decode");
        assert_eq!(decoded.code, 5);
        assert_eq!(decoded.request_id, ID.to_vec());
    }

    #[test]
    fn w03_probe_frame_literals() {
        let expected: Vec<u8> = vec![
            0x0a, 0x10, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
            0x01, 0x01, 0x01, 0x01, // request_id
            0x10, 0x01, // sequence 1
            0x22, 0x03, 0x0a, 0x01, 0x01, // sample { data: [1] }
        ];
        let frame = wire::ProbeFrame {
            request_id: ID.to_vec(),
            sequence: 1,
            event: Some(wire::probe_frame::Event::Sample(wire::ProbeSample {
                data: vec![1],
            })),
        };
        assert_eq!(frame.encode_to_vec(), expected);

        let decoded = wire::ProbeFrame::decode(expected.as_slice()).expect("decode");
        assert_eq!(decoded.sequence, 1);
        match decoded.event {
            Some(wire::probe_frame::Event::Sample(sample)) => assert_eq!(sample.data, vec![1]),
            other => panic!("unexpected {other:?}"),
        }

        let start = frame_from_event(
            id(),
            ProbeEvent::Start {
                negotiated: NegotiationResult::new(
                    id(),
                    PROTOCOL_V1,
                    vec![1, 2],
                    vec![1, 2],
                    ServiceRole::SearchNode,
                    TransportLimits::new(16_384, 10_000, 128, 8_192, 1_000, 1_048_576),
                ),
                sample_count: 2,
                sample_bytes: 3,
                interval_ms: 4,
            },
        );
        assert_eq!(start.sequence, 0);
        assert!(matches!(
            start.event,
            Some(wire::probe_frame::Event::Start(_))
        ));

        let end = frame_from_event(
            id(),
            ProbeEvent::End {
                sequence: 4,
                emitted_samples: 3,
                payload_bytes: 51,
            },
        );
        let decoded = wire::ProbeFrame::decode(end.encode_to_vec().as_slice()).expect("decode");
        match decoded.event {
            Some(wire::probe_frame::Event::End(end)) => {
                assert_eq!(end.emitted_samples, 3);
                assert_eq!(end.payload_bytes, 51);
            }
            other => panic!("unexpected {other:?}"),
        }

        let empty = wire::ProbeFrame {
            request_id: ID.to_vec(),
            sequence: 0,
            event: None,
        };
        let decoded = wire::ProbeFrame::decode(empty.encode_to_vec().as_slice()).expect("decode");
        assert!(decoded.event.is_none());
    }

    #[test]
    fn w04_malformed_payloads_fail_closed() {
        assert!(wire::CallHeader::decode(vec![0x0a, 0x10, 0x01].as_slice()).is_err());
        assert!(wire::CallHeader::decode(vec![0xff].as_slice()).is_err());
        let unknown = vec![0x78, 0x07];
        let decoded = wire::CallHeader::decode(unknown.as_slice()).expect("decodes");
        let input = header_from_wire(decoded);
        assert!(input.request_id.is_empty());
        assert!(RequestId::new(&input.request_id).is_err());
    }

    #[test]
    fn w05_service_and_method_paths_are_frozen() {
        use tonic::server::NamedService;
        assert_eq!(
            <wire::internal_node_control_server::InternalNodeControlServer<()> as NamedService>::NAME,
            "quervant.internal.control.v1.InternalNodeControl"
        );
        assert_eq!(wire::NegotiateRequest { header: None }.encoded_len(), 0);
    }

    // -------------------------------------------------- F1-E01 .. F1-E07 codec

    #[test]
    fn f1_e02_early_and_correlated_invalid_request() {
        // code1 with no id is usable only while early.
        match call_error_from_status(detail_status(ErrorCode::InvalidRequest, vec![]), id(), true) {
            CallError::Remote(remote) => {
                assert_eq!(remote.code(), ErrorCode::InvalidRequest, "F1-E02");
                assert_eq!(remote.request_id(), None, "F1-E02");
            }
            other => panic!("F1-E02 early code1 expected Remote, got {other:?}"),
        }
        // code1 with the exact id is accepted in either phase.
        for allow_early in [true, false] {
            match call_error_from_status(
                detail_status(ErrorCode::InvalidRequest, ID.to_vec()),
                id(),
                allow_early,
            ) {
                CallError::Remote(remote) => {
                    assert_eq!(remote.code(), ErrorCode::InvalidRequest);
                    assert_eq!(remote.request_id(), Some(id()), "F1-E02");
                }
                other => panic!("F1-E02 correlated code1 expected Remote, got {other:?}"),
            }
        }
    }

    #[test]
    fn f1_e03_auth_codes_are_early_only_and_uncorrelated() {
        for code in [ErrorCode::Unauthenticated, ErrorCode::Forbidden] {
            match call_error_from_status(detail_status(code, vec![]), id(), true) {
                CallError::Remote(remote) => {
                    assert_eq!(remote.code(), code, "F1-E03");
                    assert_eq!(remote.request_id(), None, "F1-E03");
                }
                other => panic!("F1-E03 {code:?} early expected Remote, got {other:?}"),
            }
            // Any non-empty id is rejected even with allow_early.
            assert!(
                matches!(
                    call_error_from_status(detail_status(code, ID.to_vec()), id(), true),
                    CallError::ProtocolViolation(ProtocolViolation::Reply)
                ),
                "F1-E03 {code:?} correlated rejected"
            );
            // The same empty-id status after Start is rejected.
            assert!(
                matches!(
                    call_error_from_status(detail_status(code, vec![]), id(), false),
                    CallError::ProtocolViolation(ProtocolViolation::Reply)
                ),
                "F1-E03 {code:?} not early rejected"
            );
        }
    }

    #[test]
    fn f1_e04_post_envelope_codes_require_exact_correlation() {
        let codes = [
            ErrorCode::IncompatibleProtocol,
            ErrorCode::UnsupportedRequiredCapability,
            ErrorCode::ResourceExhausted,
            ErrorCode::DeadlineExceeded,
            ErrorCode::Cancelled,
            ErrorCode::Unavailable,
            ErrorCode::Internal,
            ErrorCode::UnsupportedOperation,
        ];
        for code in codes {
            for allow_early in [true, false] {
                match call_error_from_status(detail_status(code, ID.to_vec()), id(), allow_early) {
                    CallError::Remote(remote) => {
                        assert_eq!(remote.code(), code, "F1-E04");
                        assert_eq!(remote.request_id(), Some(id()), "F1-E04");
                    }
                    other => panic!("F1-E04 {code:?} expected Remote, got {other:?}"),
                }
                assert!(
                    matches!(
                        call_error_from_status(detail_status(code, vec![]), id(), allow_early),
                        CallError::ProtocolViolation(ProtocolViolation::Reply)
                    ),
                    "F1-E04 {code:?} empty id rejected"
                );
            }
        }
    }

    #[test]
    fn f1_e05_incomplete_stream_is_client_local_only() {
        for request_id in [vec![], ID.to_vec()] {
            assert!(
                matches!(
                    call_error_from_status(
                        detail_status(ErrorCode::IncompleteStream, request_id),
                        id(),
                        true
                    ),
                    CallError::ProtocolViolation(ProtocolViolation::Reply)
                ),
                "F1-E05 code12 never accepted as remote"
            );
        }
        // The stable mapping for all twelve codes remains tested.
        let expected = [
            (ErrorCode::InvalidRequest, tonic::Code::InvalidArgument),
            (ErrorCode::Unauthenticated, tonic::Code::Unauthenticated),
            (ErrorCode::Forbidden, tonic::Code::PermissionDenied),
            (
                ErrorCode::IncompatibleProtocol,
                tonic::Code::FailedPrecondition,
            ),
            (
                ErrorCode::UnsupportedRequiredCapability,
                tonic::Code::FailedPrecondition,
            ),
            (ErrorCode::ResourceExhausted, tonic::Code::ResourceExhausted),
            (ErrorCode::DeadlineExceeded, tonic::Code::DeadlineExceeded),
            (ErrorCode::Cancelled, tonic::Code::Cancelled),
            (ErrorCode::Unavailable, tonic::Code::Unavailable),
            (ErrorCode::Internal, tonic::Code::Internal),
            (ErrorCode::UnsupportedOperation, tonic::Code::Unimplemented),
            (ErrorCode::IncompleteStream, tonic::Code::DataLoss),
        ];
        for (code, grpc) in expected {
            assert_eq!(grpc_code_for(code), grpc, "F1-E05 mapping {code:?}");
            assert_eq!(
                code.as_u32(),
                ErrorCode::from_u32(code.as_u32()).unwrap().as_u32()
            );
        }
    }

    #[test]
    fn f1_e06_malformed_details_are_never_remote() {
        // Zero code, unknown code, truncated protobuf, oversize.
        let cases: Vec<Vec<u8>> = vec![
            vec![0x08, 0x00],
            vec![0x08, 0x63],
            vec![0x08],
            vec![0xff],
            vec![0u8; MAX_ERROR_DETAIL_BYTES + 1],
        ];
        for bytes in cases {
            let status = tonic::Status::with_details(
                tonic::Code::FailedPrecondition,
                "ignored",
                bytes.clone().into(),
            );
            assert!(
                matches!(
                    call_error_from_status(status, id(), true),
                    CallError::ProtocolViolation(ProtocolViolation::Reply)
                ),
                "F1-E06 {bytes:?}"
            );
        }
        // Mismatched gRPC status for a known code.
        let detail = wire::ErrorDetail {
            code: ErrorCode::Forbidden.as_u32(),
            request_id: ID.to_vec(),
        };
        let status = tonic::Status::with_details(
            tonic::Code::Internal,
            "ignored",
            detail.encode_to_vec().into(),
        );
        assert!(matches!(
            call_error_from_status(status, id(), true),
            CallError::ProtocolViolation(ProtocolViolation::Reply)
        ));
        // Wrong / zero / 15 / 17 byte ids.
        for bad in [vec![0u8; 16], vec![0x02; 15], vec![0x02; 17]] {
            assert!(matches!(
                call_error_from_status(
                    detail_status(ErrorCode::Forbidden, bad.clone()),
                    id(),
                    false
                ),
                CallError::ProtocolViolation(ProtocolViolation::Reply)
            ));
        }
        // A correct post-envelope detail passes with exact correlation.
        assert!(matches!(
            call_error_from_status(
                detail_status(ErrorCode::DeadlineExceeded, ID.to_vec()),
                id(),
                false
            ),
            CallError::Remote(_)
        ));
        // Codes 2/3 are early-only: a correlated auth/forbidden detail is invalid.
        assert!(matches!(
            call_error_from_status(
                detail_status(ErrorCode::Forbidden, ID.to_vec()),
                id(),
                false
            ),
            CallError::ProtocolViolation(ProtocolViolation::Reply)
        ));
    }

    #[test]
    fn f1_e07_bare_transport_status_and_fixed_display() {
        let status = tonic::Status::new(tonic::Code::PermissionDenied, "D01-SENTINEL-RAW-STATUS");
        match call_error_from_status(status, id(), true) {
            CallError::Transport(TransportFailure::Status(code)) => {
                assert_eq!(code, tonic::Code::PermissionDenied, "F1-E07");
            }
            other => panic!("F1-E07 expected transport, got {other:?}"),
        }
        assert_eq!(
            CallError::Transport(TransportFailure::Status(tonic::Code::PermissionDenied))
                .to_string(),
            "transport status failure"
        );
    }

    // ------------------------------------------- F1-V01 .. F1-V05 reply checks

    #[test]
    fn f1_v01_valid_negotiate_and_probe_replies_are_accepted() {
        let negotiate =
            validate_negotiation_reply(&valid_reply(), &header(), id(), Method::Negotiate)
                .expect("F1-V01 negotiate");
        assert_eq!(negotiate.selected_version(), 1);
        assert_eq!(negotiate.enabled_capabilities(), &[1, 2]);

        let probe_reply = wire::NegotiationReply {
            request_id: ID.to_vec(),
            selected_version: 1,
            supported_capabilities: vec![1, 2],
            enabled_capabilities: vec![1, 2],
            server_role: 4,
            limits: Some(valid_limits()),
        };
        let probe =
            validate_negotiation_reply(&probe_reply, &probe_header(), id(), Method::ProbeTransport)
                .expect("F1-V01 probe");
        assert_eq!(probe.enabled_capabilities(), &[1, 2]);

        // An unknown optional capability that is merely advertised stays disabled.
        let mut reply = valid_reply();
        reply.supported_capabilities = vec![1, 2, 9];
        reply.enabled_capabilities = vec![1, 2];
        let result = validate_negotiation_reply(&reply, &header(), id(), Method::Negotiate)
            .expect("F1-V01 advertised unknown");
        assert!(!result.enabled_capabilities().contains(&9));
    }

    #[test]
    fn f1_v02_message_ceiling_is_exactly_16384() {
        for bad in [0u32, 1, 16_383, 16_385, u32::MAX] {
            let mut reply = valid_reply();
            reply.limits = Some(wire::TransportLimits {
                max_message_bytes: bad,
                ..valid_limits()
            });
            assert!(
                validate_negotiation_reply(&reply, &header(), id(), Method::Negotiate).is_err(),
                "F1-V02 {bad}"
            );
        }
        let mut reply = valid_reply();
        reply.limits = Some(wire::TransportLimits {
            max_message_bytes: 16_384,
            ..valid_limits()
        });
        assert!(validate_negotiation_reply(&reply, &header(), id(), Method::Negotiate).is_ok());

        // Remaining limits keep their original bounds; zero interval is allowed.
        for mutate in [
            |l: &mut wire::TransportLimits| l.max_timeout_ms = 0,
            |l: &mut wire::TransportLimits| l.max_probe_samples = 0,
            |l: &mut wire::TransportLimits| l.max_sample_bytes = 0,
            |l: &mut wire::TransportLimits| l.max_interval_ms = 1_001,
            |l: &mut wire::TransportLimits| l.max_probe_payload_bytes = 0,
        ] {
            let mut limits = valid_limits();
            mutate(&mut limits);
            let mut reply = valid_reply();
            reply.limits = Some(limits);
            assert!(
                validate_negotiation_reply(&reply, &header(), id(), Method::Negotiate).is_err()
            );
        }
        let mut ok = valid_limits();
        ok.max_interval_ms = 0;
        let mut reply = valid_reply();
        reply.limits = Some(ok);
        assert!(validate_negotiation_reply(&reply, &header(), id(), Method::Negotiate).is_ok());
    }

    #[test]
    fn f1_v03_reply_field_and_list_invariants() {
        struct Case {
            name: &'static str,
            mutate: fn(&mut wire::NegotiationReply),
        }
        let cases = [
            Case {
                name: "wrong id",
                mutate: |r| r.request_id = vec![0x09; 16],
            },
            Case {
                name: "wrong version",
                mutate: |r| r.selected_version = 2,
            },
            Case {
                name: "wrong role",
                mutate: |r| r.server_role = 1,
            },
            Case {
                name: "unknown role",
                mutate: |r| r.server_role = 9,
            },
            Case {
                name: "missing limits",
                mutate: |r| r.limits = None,
            },
            Case {
                name: "noncanonical enabled",
                mutate: |r| r.enabled_capabilities = vec![2, 1],
            },
            Case {
                name: "duplicate advertised",
                mutate: |r| r.supported_capabilities = vec![1, 1, 2],
            },
            Case {
                name: "advertised missing negotiation",
                mutate: |r| {
                    r.supported_capabilities = vec![2];
                    r.enabled_capabilities = vec![2];
                },
            },
            Case {
                name: "missing required enabled",
                mutate: |r| r.enabled_capabilities = vec![2],
            },
            Case {
                name: "extra enabled",
                mutate: |r| {
                    r.supported_capabilities = vec![1, 2, 3];
                    r.enabled_capabilities = vec![1, 2, 3];
                },
            },
            Case {
                name: "zero advertised",
                mutate: |r| r.supported_capabilities = vec![0, 1, 2],
            },
            Case {
                name: "empty advertised",
                mutate: |r| r.supported_capabilities = vec![],
            },
            Case {
                name: "too many advertised",
                mutate: |r| r.supported_capabilities = (1..=17).collect(),
            },
        ];
        for case in cases {
            let mut reply = valid_reply();
            (case.mutate)(&mut reply);
            assert!(
                validate_negotiation_reply(&reply, &header(), id(), Method::Negotiate).is_err(),
                "F1-V03 {}",
                case.name
            );
        }
    }

    #[test]
    fn f1_v04_probe_reply_requires_required_and_enabled_capability_two() {
        // Correct: required 2 and enabled 2.
        assert!(
            validate_negotiation_reply(
                &valid_reply(),
                &probe_header(),
                id(),
                Method::ProbeTransport
            )
            .is_ok(),
            "F1-V04 correct probe reply"
        );

        // Omitted entirely.
        let mut omitted = probe_header();
        omitted.required_capabilities = vec![];
        omitted.optional_capabilities = vec![];
        let mut reply = valid_reply();
        reply.enabled_capabilities = vec![];
        assert!(
            validate_negotiation_reply(&reply, &omitted, id(), Method::ProbeTransport).is_err(),
            "F1-V04 omitted cap2"
        );

        // Optional-only.
        let mut optional_only = probe_header();
        optional_only.required_capabilities = vec![];
        optional_only.optional_capabilities = vec![2];
        assert!(
            validate_negotiation_reply(
                &valid_reply(),
                &optional_only,
                id(),
                Method::ProbeTransport
            )
            .is_err(),
            "F1-V04 optional-only cap2"
        );

        // Negotiate needs no capability at all.
        let mut bare = header();
        bare.required_capabilities = vec![];
        bare.optional_capabilities = vec![];
        let mut reply = valid_reply();
        reply.enabled_capabilities = vec![];
        assert!(
            validate_negotiation_reply(&reply, &bare, id(), Method::Negotiate).is_ok(),
            "F1-V04 bare negotiate"
        );
    }

    #[test]
    fn f1_v05_advertised_timeout_must_cover_the_body_budget() {
        let mut header = header();
        header.timeout_ms = 1_000;
        let mut exact = valid_limits();
        exact.max_timeout_ms = 1_000;
        let mut reply = valid_reply();
        reply.limits = Some(exact);
        assert!(
            validate_negotiation_reply(&reply, &header, id(), Method::Negotiate).is_ok(),
            "F1-V05 exact budget"
        );

        let mut one_less = valid_limits();
        one_less.max_timeout_ms = 999;
        let mut reply = valid_reply();
        reply.limits = Some(one_less);
        assert!(
            validate_negotiation_reply(&reply, &header, id(), Method::Negotiate).is_err(),
            "F1-V05 one less rejected"
        );

        // Same rule for the probe method.
        let mut probe_header = probe_header();
        probe_header.timeout_ms = 1_000;
        let mut probe_less = valid_limits();
        probe_less.max_timeout_ms = 1;
        let mut reply = valid_reply();
        reply.limits = Some(probe_less);
        assert!(
            validate_negotiation_reply(&reply, &probe_header, id(), Method::ProbeTransport)
                .is_err(),
            "F1-V05 probe one less rejected"
        );
    }

    // -------------------------------------------------------- misc contracts

    #[test]
    fn u25_negotiation_reply_respects_the_message_ceiling() {
        let reply = negotiation_to_wire(&NegotiationResult::new(
            id(),
            PROTOCOL_V1,
            vec![1, 2],
            vec![1, 2],
            ServiceRole::SearchNode,
            TransportLimits::new(16_384, 10_000, 128, 8_192, 1_000, 1_048_576),
        ));
        assert!(reply.encoded_len() <= crate::service::MAX_MESSAGE_BYTES);

        let start = frame_from_event(
            id(),
            ProbeEvent::Start {
                negotiated: NegotiationResult::new(
                    id(),
                    PROTOCOL_V1,
                    vec![1, 2],
                    vec![1, 2],
                    ServiceRole::SearchNode,
                    TransportLimits::new(16_384, 10_000, 128, 8_192, 1_000, 1_048_576),
                ),
                sample_count: 128,
                sample_bytes: 8_192,
                interval_ms: 1_000,
            },
        );
        assert!(start.encoded_len() <= crate::service::MAX_MESSAGE_BYTES);

        let sample = frame_from_event(
            id(),
            ProbeEvent::Sample {
                sequence: 128,
                data: vec![7u8; 8_192],
            },
        );
        assert!(sample.encoded_len() <= crate::service::MAX_MESSAGE_BYTES);

        let end = frame_from_event(
            id(),
            ProbeEvent::End {
                sequence: 129,
                emitted_samples: 128,
                payload_bytes: 1_048_576,
            },
        );
        assert!(end.encoded_len() <= crate::service::MAX_MESSAGE_BYTES);
    }

    #[test]
    fn frame_correlation_and_probe_conversions() {
        let frame = frame_from_event(
            id(),
            ProbeEvent::Sample {
                sequence: 1,
                data: vec![1; 3],
            },
        );
        assert!(frame_matches(&frame, id()));
        let other = RequestId::new(&[0x03; 16]).expect("id");
        assert!(!frame_matches(&frame, other));

        let request = wire::ProbeRequest {
            header: None,
            sample_count: 3,
            sample_bytes: 17,
            interval_ms: 0,
        };
        assert_eq!(
            probe_input_from_wire(&request),
            ProbeInput {
                sample_count: 3,
                sample_bytes: 17,
                interval_ms: 0,
            }
        );
        assert_eq!(ProbeSpec::new(3, 17, 0, 51).total_payload(), 51);
        assert_eq!(CAP_NEGOTIATION_V1, 1);
    }
}
