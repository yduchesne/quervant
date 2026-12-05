//! The single authoritative mapping between domain types and wire types.
//!
//! Every protobuf field, every gRPC status and every bounded error-detail blob is
//! translated here and nowhere else. Neither the domain service layer nor the
//! client wrapper interprets raw peer messages, status strings or certificate
//! data.

use prost::Message;

use crate::service::{
    ErrorCode, HeaderInput, NegotiationResult, ProbeEvent, ProbeInput, RequestId, ServiceError,
    ServiceRole, TransportLimits,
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
/// A status without a decodable, consistent, known detail blob is never promoted
/// to a typed remote application error.
pub(crate) fn call_error_from_status(status: tonic::Status, expected: RequestId) -> CallError {
    let details = status.details();
    if details.is_empty() {
        return CallError::Transport(TransportFailure::Status(status.code()));
    }
    if details.len() > MAX_ERROR_DETAIL_BYTES {
        return CallError::ProtocolViolation(ProtocolViolation::Reply);
    }
    let Ok(detail) = wire::ErrorDetail::decode(details) else {
        return CallError::ProtocolViolation(ProtocolViolation::Reply);
    };
    let Some(code) = ErrorCode::from_u32(detail.code) else {
        return CallError::ProtocolViolation(ProtocolViolation::Reply);
    };
    if grpc_code_for(code) != status.code() {
        return CallError::ProtocolViolation(ProtocolViolation::Reply);
    }
    let request_id = if detail.request_id.is_empty() {
        None
    } else {
        match RequestId::new(&detail.request_id) {
            Ok(id) if id == expected => Some(id),
            _ => return CallError::ProtocolViolation(ProtocolViolation::Reply),
        }
    };
    CallError::Remote(ServiceError::new(code, request_id))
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
    (1..=crate::service::MAX_MESSAGE_BYTES as u32).contains(&limits.max_message_bytes)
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
    use crate::service::{
        CAP_NEGOTIATION_V1, CAP_TRANSPORT_PROBE_V1, Method, Negotiated, PROTOCOL_V1, ProbeSpec,
    };

    const ID: [u8; 16] = [0x01; 16];

    fn id() -> RequestId {
        RequestId::new(&ID).expect("id")
    }

    fn valid_reply() -> wire::NegotiationReply {
        wire::NegotiationReply {
            request_id: ID.to_vec(),
            selected_version: 1,
            supported_capabilities: vec![1, 2],
            enabled_capabilities: vec![1, 2],
            server_role: 4,
            limits: Some(wire::TransportLimits {
                max_message_bytes: 16_384,
                max_timeout_ms: 10_000,
                max_probe_samples: 128,
                max_sample_bytes: 8_192,
                max_interval_ms: 1_000,
                max_probe_payload_bytes: 1_048_576,
            }),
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
        let round_trip = header_from_wire(decoded);
        assert_eq!(round_trip, input);
    }

    #[test]
    fn w01_unknown_fields_and_numeric_ids_are_preserved_or_ignored() {
        // Unknown field tag 15, varint 7 appended after a valid header.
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

        // Unknown numeric required capability survives decoding unchanged.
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

        // Packed and unpacked repeated encodings decode to the same list.
        let unpacked: Vec<u8> = vec![0x12, 0x01, 0x01, 0x12, 0x01, 0x02];
        let decoded = wire::CallHeader::decode(unpacked.as_slice()).expect("decode");
        assert_eq!(decoded.supported_versions, vec![1, 2]);
    }

    #[test]
    fn w02_error_detail_literals_and_status_mapping() {
        // code 5 without a request id
        let no_id: Vec<u8> = vec![0x08, 0x05];
        let decoded = wire::ErrorDetail::decode(no_id.as_slice()).expect("decode");
        assert_eq!(decoded.code, 5);
        assert!(decoded.request_id.is_empty());

        let mut with_id = vec![0x08, 0x05, 0x12, 0x10];
        with_id.extend_from_slice(&ID);
        let decoded = wire::ErrorDetail::decode(with_id.as_slice()).expect("decode");
        assert_eq!(decoded.code, 5);
        assert_eq!(decoded.request_id, ID.to_vec());

        let error = ServiceError::new(ErrorCode::UnsupportedRequiredCapability, Some(id()));
        let status = status_from_error(&error);
        assert_eq!(status.code(), tonic::Code::FailedPrecondition);
        assert_eq!(status.message(), "unsupported required capability");
        assert!(matches!(
            call_error_from_status(status, id()),
            CallError::Remote(remote) if remote.code() == ErrorCode::UnsupportedRequiredCapability
        ));

        // Zero, unknown and truncated details are never typed successes.
        for bytes in [vec![0x08, 0x00], vec![0x08, 0x63], vec![0x08], vec![0xff]] {
            let status = tonic::Status::with_details(
                tonic::Code::FailedPrecondition,
                "ignored",
                bytes.clone().into(),
            );
            assert!(
                matches!(
                    call_error_from_status(status, id()),
                    CallError::ProtocolViolation(ProtocolViolation::Reply)
                ),
                "{bytes:?}"
            );
        }
    }

    #[test]
    fn u13_every_code_maps_to_its_grpc_status_and_display() {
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
            assert_eq!(grpc_code_for(code), grpc, "{code:?}");
            let status = status_from_error(&ServiceError::new(code, Some(id())));
            assert_eq!(status.code(), grpc);
            assert_eq!(status.message(), code.message());
            match call_error_from_status(status, id()) {
                CallError::Remote(remote) => assert_eq!(remote.code(), code),
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    #[test]
    fn u31_details_must_match_status_and_request_id() {
        // Mismatched gRPC code for the declared domain code.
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
            call_error_from_status(status, id()),
            CallError::ProtocolViolation(_)
        ));

        // Foreign request id.
        let other = RequestId::new(&[0x02; 16]).expect("id");
        let detail = wire::ErrorDetail {
            code: ErrorCode::Forbidden.as_u32(),
            request_id: other.to_bytes().to_vec(),
        };
        let status = tonic::Status::with_details(
            tonic::Code::PermissionDenied,
            "ignored",
            detail.encode_to_vec().into(),
        );
        assert!(matches!(
            call_error_from_status(status, id()),
            CallError::ProtocolViolation(_)
        ));

        // Oversized details blob.
        let status = tonic::Status::with_details(
            tonic::Code::PermissionDenied,
            "ignored",
            vec![0u8; MAX_ERROR_DETAIL_BYTES + 1].into(),
        );
        assert!(matches!(
            call_error_from_status(status, id()),
            CallError::ProtocolViolation(_)
        ));

        // Early rejection without an id is still a typed remote error.
        let status = tonic::Status::with_details(
            tonic::Code::Unauthenticated,
            "ignored",
            vec![0x08, 0x02].into(),
        );
        match call_error_from_status(status, id()) {
            CallError::Remote(remote) => {
                assert_eq!(remote.code(), ErrorCode::Unauthenticated);
                assert_eq!(remote.request_id(), None);
            }
            other => panic!("unexpected {other:?}"),
        }

        // Absent details are a transport failure, never a typed application error.
        let status = tonic::Status::new(tonic::Code::PermissionDenied, "raw peer text");
        match call_error_from_status(status, id()) {
            CallError::Transport(TransportFailure::Status(code)) => {
                assert_eq!(code, tonic::Code::PermissionDenied);
            }
            other => panic!("unexpected {other:?}"),
        }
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

        // Start/End oneof tags 3 and 5.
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
        let encoded = start.encode_to_vec();
        let decoded = wire::ProbeFrame::decode(encoded.as_slice()).expect("decode");
        assert!(matches!(
            decoded.event,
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

        // A frame with no event keeps the oneof absent.
        let empty = wire::ProbeFrame {
            request_id: ID.to_vec(),
            sequence: 0,
            event: None,
        };
        let decoded = wire::ProbeFrame::decode(empty.encode_to_vec().as_slice()).expect("decode");
        assert!(decoded.event.is_none());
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

    #[test]
    fn w04_malformed_payloads_fail_closed() {
        // Truncated request id body.
        let truncated = vec![0x0a, 0x10, 0x01];
        assert!(wire::CallHeader::decode(truncated.as_slice()).is_err());
        // Invalid varint.
        assert!(wire::CallHeader::decode(vec![0xff].as_slice()).is_err());
        // Unknown-only message decodes to a header with no request id, which the
        // service validator rejects as an invalid request.
        let unknown = vec![0x78, 0x07];
        let decoded = wire::CallHeader::decode(unknown.as_slice()).expect("decodes");
        let input = header_from_wire(decoded);
        assert!(input.request_id.is_empty());
        assert!(RequestId::new(&input.request_id).is_err());
    }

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
    fn u29_negotiation_reply_validation_is_independent_and_literal() {
        let requested = header();
        let reply = valid_reply();
        let result = validate_negotiation_reply(&reply, &requested, id()).expect("valid reply");
        assert_eq!(result.selected_version(), 1);
        assert_eq!(result.enabled_capabilities(), &[1, 2]);
        assert_eq!(result.server_role(), ServiceRole::SearchNode);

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
                name: "invalid limits",
                mutate: |r| {
                    r.limits.as_mut().expect("limits").max_message_bytes = 0;
                },
            },
            Case {
                name: "required not enabled",
                mutate: |r| r.enabled_capabilities = vec![2],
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
                name: "unrequested enabled",
                mutate: |r| r.enabled_capabilities = vec![1, 2, 3],
            },
            Case {
                name: "unknown enabled",
                mutate: |r| r.enabled_capabilities = vec![1, 2, 99],
            },
            Case {
                name: "zero advertised",
                mutate: |r| r.supported_capabilities = vec![0, 1, 2],
            },
            Case {
                name: "empty advertised",
                mutate: |r| r.supported_capabilities = vec![],
            },
        ];
        for case in cases {
            let mut reply = valid_reply();
            (case.mutate)(&mut reply);
            assert!(
                validate_negotiation_reply(&reply, &requested, id()).is_err(),
                "{} must be rejected",
                case.name
            );
        }

        // An optional capability that the server does not advertise is simply not
        // enabled; that is a valid reply.
        let requested_optional = HeaderInput {
            request_id: ID.to_vec(),
            supported_versions: vec![1],
            required_capabilities: vec![],
            optional_capabilities: vec![99],
            timeout_ms: 1_000,
        };
        let mut reply = valid_reply();
        reply.enabled_capabilities = vec![];
        assert!(validate_negotiation_reply(&reply, &requested_optional, id()).is_ok());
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

        let spec = ProbeSpec::new(3, 17, 0, 51);
        assert_eq!(spec.total_payload(), 51);
        let _ = (Negotiated::new(PROTOCOL_V1, vec![1]), Method::Negotiate);
        assert_eq!(CAP_NEGOTIATION_V1, 1);
        assert_eq!(CAP_TRANSPORT_PROBE_V1, 2);
    }
}
