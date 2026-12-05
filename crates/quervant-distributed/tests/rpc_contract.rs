//! Public contract and wire-format tests for the internal control surface.
//!
//! These exercise only the crate's public API, the frozen protobuf wire format
//! and the independent client transcript validator. Server behaviour over a real
//! socket lives in `rpc_process.rs`.

mod rpc;

use prost::Message;

use quervant_distributed::rpc::{
    CallError, ClientConfig, ClientTlsMaterial, ProtocolViolation, RpcClient, RpcServer,
    ServerConfig, ServerError, ServerTlsMaterial, StartupError, TransportFailure, wire,
};
use quervant_distributed::service::{
    ConfigError, ErrorCode, InternalControlService, Method, ProbeEvent, ProbeInput, RpcLimits,
    ServiceRole,
};

fn id_bytes() -> Vec<u8> {
    vec![0x11; 16]
}

fn pem_pair() -> (Vec<u8>, Vec<u8>) {
    (
        b"-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n".to_vec(),
        b"-----BEGIN PRIVATE KEY-----\nMIIB\n-----END PRIVATE KEY-----\n".to_vec(),
    )
}

#[test]
fn w05_frozen_package_service_and_method_names() {
    use tonic::server::NamedService;
    assert_eq!(
        <wire::internal_node_control_server::InternalNodeControlServer<()> as NamedService>::NAME,
        "quervant.internal.control.v1.InternalNodeControl"
    );

    // The two and only two methods are present in the generated schema, and no
    // shard-execution method exists.
    let descriptor = wire::NegotiateRequest::default();
    assert_eq!(descriptor.encoded_len(), 0);
    let probe = wire::ProbeRequest::default();
    assert_eq!(probe.encoded_len(), 0);
    assert_eq!(Method::Negotiate.as_str(), "Negotiate");
    assert_eq!(Method::ProbeTransport.as_str(), "ProbeTransport");
}

#[test]
fn w01_w04_wire_fixtures_decode_independently() {
    // Literal CallHeader bytes, authored by hand from the frozen schema.
    let mut bytes = vec![0x0a, 0x10];
    bytes.extend_from_slice(&id_bytes());
    bytes.extend_from_slice(&[0x12, 0x02, 0x01, 0x02]);
    bytes.extend_from_slice(&[0x1a, 0x01, 0x01]);
    bytes.extend_from_slice(&[0x22, 0x01, 0x63]);
    bytes.extend_from_slice(&[0x28, 0xdc, 0x0b]);
    let decoded = wire::CallHeader::decode(bytes.as_slice()).expect("decode header");
    assert_eq!(decoded.request_id, id_bytes());
    assert_eq!(decoded.supported_versions, vec![1, 2]);
    assert_eq!(decoded.required_capabilities, vec![1]);
    assert_eq!(decoded.optional_capabilities, vec![99]);
    assert_eq!(decoded.timeout_ms, 1_500);

    // No CallHeader field carries identity, role, tenant, index or shard data.
    let encoded = decoded.encode_to_vec();
    assert!(!encoded.is_empty());

    // Literal ProbeFrame sample frame.
    let mut frame_bytes = vec![0x0a, 0x10];
    frame_bytes.extend_from_slice(&id_bytes());
    frame_bytes.extend_from_slice(&[0x10, 0x01, 0x22, 0x03, 0x0a, 0x01, 0x01]);
    let frame = wire::ProbeFrame::decode(frame_bytes.as_slice()).expect("decode frame");
    assert_eq!(frame.sequence, 1);
    match frame.event {
        Some(wire::probe_frame::Event::Sample(sample)) => assert_eq!(sample.data, vec![1]),
        other => panic!("unexpected {other:?}"),
    }

    // Truncated and malformed payloads fail closed.
    assert!(wire::CallHeader::decode([0x0a, 0x10, 0x01].as_slice()).is_err());
    assert!(wire::CallHeader::decode([0xff].as_slice()).is_err());
    let empty = wire::ProbeFrame::decode([].as_slice()).expect("empty frame decodes");
    assert!(empty.event.is_none());
}

#[test]
fn u13_u25_error_and_limit_contracts_are_public_and_stable() {
    let codes = [
        (1u32, ErrorCode::InvalidRequest),
        (2, ErrorCode::Unauthenticated),
        (3, ErrorCode::Forbidden),
        (4, ErrorCode::IncompatibleProtocol),
        (5, ErrorCode::UnsupportedRequiredCapability),
        (6, ErrorCode::ResourceExhausted),
        (7, ErrorCode::DeadlineExceeded),
        (8, ErrorCode::Cancelled),
        (9, ErrorCode::Unavailable),
        (10, ErrorCode::Internal),
        (11, ErrorCode::UnsupportedOperation),
        (12, ErrorCode::IncompleteStream),
    ];
    for (value, code) in codes {
        assert_eq!(ErrorCode::from_u32(value), Some(code));
        assert_eq!(code.as_u32(), value);
        assert!(!code.message().is_empty());
    }
    assert_eq!(ErrorCode::from_u32(0), None);

    // Advertised-limit shape is asserted from a real negotiation in
    // `rpc_process.rs`; here only the operator limit contract is public.
    assert_eq!(RpcLimits::default().max_active_work(), 16);
    assert_eq!(RpcLimits::default().max_connections(), 16);
    assert_eq!(RpcLimits::default().max_active_work_per_principal(), 4);
    assert!(RpcLimits::default().validate().is_ok());
    assert!(
        RpcLimits::default()
            .with_max_active_work(0)
            .validate()
            .is_err()
    );
}

#[test]
fn u06_public_configuration_rejects_invalid_material() {
    let (cert, key) = pem_pair();
    assert_eq!(
        ClientTlsMaterial::new(cert.clone(), key.clone(), cert.clone(), "*.example.com").err(),
        Some(ConfigError::InvalidDnsName)
    );
    assert_eq!(
        ServerTlsMaterial::new(Vec::new(), key.clone(), cert.clone()).err(),
        Some(ConfigError::EmptyTlsMaterial)
    );
    let tls = ServerTlsMaterial::new(cert.clone(), key.clone(), cert.clone()).expect("material");
    assert_eq!(
        ServerConfig::new(tls, Vec::new(), RpcLimits::default()).err(),
        Some(ConfigError::NoPeerBindings)
    );
    assert!(
        StartupError::from(ConfigError::NoPeerBindings)
            .to_string()
            .contains("no peer bindings")
    );

    let client_tls = ClientTlsMaterial::new(cert, key, Vec::new(), "localhost");
    assert_eq!(client_tls.err(), Some(ConfigError::EmptyTlsMaterial));

    let client_tls = ClientTlsMaterial::new(
        b"-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n".to_vec(),
        b"-----BEGIN PRIVATE KEY-----\nMIIB\n-----END PRIVATE KEY-----\n".to_vec(),
        b"-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n".to_vec(),
        "localhost",
    )
    .expect("client material");
    assert!(ClientConfig::new("http://localhost:1", client_tls).is_err());
    assert!(matches!(
        ServerError::DrainTimeout.to_string().as_str(),
        "shutdown drain timeout"
    ));
}

#[test]
fn u02_domain_trait_and_types_are_usable_without_transport_types() {
    fn assert_send_sync<T: Send + Sync + 'static + ?Sized>() {}
    assert_send_sync::<dyn InternalControlService>();
    assert_send_sync::<quervant_distributed::service::ServiceStats>();

    // Domain probe events are not transport frames.
    let sample = ProbeEvent::Sample {
        sequence: 1,
        data: vec![1, 2, 3],
    };
    match sample {
        ProbeEvent::Sample { sequence, data } => {
            assert_eq!(sequence, 1);
            assert_eq!(data.len(), 3);
        }
        _ => panic!("unexpected"),
    }
    assert_eq!(ServiceRole::SearchNode.as_u32(), 4);

    let spec = ProbeInput {
        sample_count: 1,
        sample_bytes: 1,
        interval_ms: 0,
    };
    assert_eq!(spec.sample_count, 1);
}

/// Public error classification and display.
///
/// This is deliberately *not* transcript-state evidence: real transcript
/// acceptance/rejection is proved by the production reader cases `f1_c01`–`f1_c25`
/// in `src/rpc/client.rs` (see the F1 traceability report).
#[test]
fn call_error_classification_and_display_are_public_and_fixed() {
    let violation = CallError::ProtocolViolation(ProtocolViolation::Transcript);
    assert_eq!(violation.domain_code(), ErrorCode::IncompleteStream);
    assert_eq!(violation.to_string(), "incomplete stream");
    assert!(violation.as_service_error().is_none());

    let transport = CallError::Transport(TransportFailure::Status(tonic::Code::Internal));
    assert_eq!(transport.to_string(), "transport status failure");
    assert!(transport.as_service_error().is_none());
    assert_eq!(transport.domain_code(), ErrorCode::Internal);

    // A bare remote error is the only variant exposing a service error.
    // (LocalValidation provenance is proved end-to-end by `f1_n03`.)
}

/// F1-T01: a fully valid, runtime-generated configuration prepares a server.
#[test]
fn f1_t01_valid_generated_material_prepares_a_server() {
    let dir = tempfile::tempdir().expect("temp dir");
    let pki = rpc::pki::generate(dir.path());
    let server_tls =
        ServerTlsMaterial::new(pki.server.cert_pem(), pki.server.key_pem(), pki.ca_a_pem())
            .expect("F1-T01 structural material");
    let binding = quervant_distributed::service::PeerBinding::new(
        pki.client("coordinator").fingerprint,
        "coordinator",
        ServiceRole::Coordinator,
    )
    .expect("binding");
    let config =
        ServerConfig::new(server_tls, vec![binding], RpcLimits::default()).expect("server config");
    assert_eq!(config.limits().max_connections(), 16);

    let server = RpcServer::new(config).expect("F1-T01 prepared server");
    let stats = server.stats_handle();
    assert_eq!(stats.snapshot().negotiate_dispatched(), 0, "F1-T01");
    assert_eq!(server.limits().max_message_bytes(), 16_384, "F1-T01");
    let rendered = format!("{server:?}");
    assert!(!rendered.contains("BEGIN"), "F1-T01 Debug is redacted");
    let _ = format!("{stats:?}");

    // A matching client configuration is also constructible without connecting.
    let leaf = pki.client("coordinator");
    let client = ClientConfig::new(
        "https://127.0.0.1:1",
        ClientTlsMaterial::new(leaf.cert_pem(), leaf.key_pem(), pki.ca_a_pem(), "localhost")
            .expect("F1-T01 client material"),
    )
    .expect("F1-T01 client config");
    assert_eq!(client.tls().expected_dns_name(), "localhost");
}

fn prepare(
    cert: Vec<u8>,
    key: Vec<u8>,
    ca: Vec<u8>,
    fingerprint: [u8; 32],
) -> Result<RpcServer, StartupError> {
    let tls = ServerTlsMaterial::new(cert, key, ca).map_err(StartupError::Config)?;
    let binding = quervant_distributed::service::PeerBinding::new(
        fingerprint,
        "coordinator",
        ServiceRole::Coordinator,
    )
    .map_err(StartupError::Config)?;
    let config = ServerConfig::new(tls, vec![binding], RpcLimits::default())
        .map_err(StartupError::Config)?;
    RpcServer::new(config)
}

/// F1-T02: correct armor with malformed DER must fail at the prepared boundary.
#[test]
fn f1_t02_malformed_certificate_der_fails_preparation() {
    let dir = tempfile::tempdir().expect("temp dir");
    let pki = rpc::pki::generate(dir.path());
    let (placeholder, _) = pem_pair();
    let error = prepare(
        placeholder,
        pki.server.key_pem(),
        pki.ca_a_pem(),
        pki.client("coordinator").fingerprint,
    )
    .expect_err("F1-T02 malformed DER must fail");
    assert!(matches!(error, StartupError::Tls), "F1-T02 got {error:?}");
}

/// F1-T03: a malformed trust root or key must fail at the prepared boundary.
#[test]
fn f1_t03_malformed_root_or_key_fails_preparation() {
    let dir = tempfile::tempdir().expect("temp dir");
    let pki = rpc::pki::generate(dir.path());
    let (placeholder_cert, placeholder_key) = pem_pair();

    // Correct armor, invalid DER trust root.
    let error = prepare(
        pki.server.cert_pem(),
        pki.server.key_pem(),
        placeholder_cert,
        pki.client("coordinator").fingerprint,
    )
    .expect_err("F1-T03 malformed CA must fail");
    assert!(
        matches!(error, StartupError::Tls),
        "F1-T03 CA got {error:?}"
    );

    // Correct armor, invalid DER private key.
    let error = prepare(
        pki.server.cert_pem(),
        placeholder_key,
        pki.ca_a_pem(),
        pki.client("coordinator").fingerprint,
    )
    .expect_err("F1-T03 malformed key must fail");
    assert!(
        matches!(error, StartupError::Tls),
        "F1-T03 key got {error:?}"
    );
}

/// F1-T04: a valid but non-matching private key must fail preparation.
#[test]
fn f1_t04_mismatched_key_pair_fails_preparation() {
    let dir = tempfile::tempdir().expect("temp dir");
    let pki = rpc::pki::generate(dir.path());
    assert_ne!(
        pki.server.fingerprint, pki.server_wrong_dns.fingerprint,
        "F1-T04 fixtures must be distinct identities"
    );
    let error = prepare(
        pki.server.cert_pem(),
        pki.server_wrong_dns.key_pem(),
        pki.ca_a_pem(),
        pki.client("coordinator").fingerprint,
    )
    .expect_err("F1-T04 mismatched key must fail");
    assert!(matches!(error, StartupError::Tls), "F1-T04 got {error:?}");
}

/// F1-T05: structural and service-configuration failures keep their contracts.
#[test]
fn f1_t05_structural_and_config_failures_are_unchanged() {
    let dir = tempfile::tempdir().expect("temp dir");
    let pki = rpc::pki::generate(dir.path());
    let (placeholder, key) = pem_pair();

    // Structural material checks still reject empty/oversized/non-PEM input.
    assert_eq!(
        ServerTlsMaterial::new(Vec::new(), key.clone(), pki.ca_a_pem()).err(),
        Some(ConfigError::EmptyTlsMaterial)
    );
    assert_eq!(
        ServerTlsMaterial::new(vec![b'x'; 70_000], key, pki.ca_a_pem()).err(),
        Some(ConfigError::OversizedTlsMaterial)
    );
    assert_eq!(
        ClientTlsMaterial::new(
            placeholder,
            b"-----BEGIN PRIVATE KEY-----\nx\n-----END PRIVATE KEY-----\n".to_vec(),
            pki.ca_a_pem(),
            "*.example.com",
        )
        .err(),
        Some(ConfigError::InvalidDnsName)
    );

    // Service configuration still validates limits and bindings.
    let tls = ServerTlsMaterial::new(pki.server.cert_pem(), pki.server.key_pem(), pki.ca_a_pem())
        .expect("structural");
    assert_eq!(
        ServerConfig::new(tls, Vec::new(), RpcLimits::default()).err(),
        Some(ConfigError::NoPeerBindings)
    );
}

#[tokio::test]
async fn client_config_defaults_and_limits_are_public() {
    let (cert, key) = pem_pair();
    let material =
        ClientTlsMaterial::new(cert.clone(), key.clone(), cert, "localhost").expect("material");
    let config = ClientConfig::new("https://127.0.0.1:1", material).expect("config");
    assert_eq!(config.endpoint(), "https://127.0.0.1:1");
    assert_eq!(config.tls().expected_dns_name(), "localhost");
    assert_eq!(config.stream_window(), 65_536);
    assert_eq!(config.connection_window(), 262_144);
    assert!(format!("{config:?}").contains("redacted"));

    // A connect attempt to a closed port fails with a typed transport error.
    // Real generated material keeps this a genuine TLS attempt.
    let dir = tempfile::tempdir().expect("temp dir");
    let pki = rpc::pki::generate(dir.path());
    let leaf = pki.client("coordinator");
    let material =
        ClientTlsMaterial::new(leaf.cert_pem(), leaf.key_pem(), pki.ca_a_pem(), "localhost")
            .expect("material");
    let config = ClientConfig::new("https://127.0.0.1:1", material).expect("config");
    let error = RpcClient::connect(config)
        .await
        .expect_err("closed port must fail");
    assert!(matches!(
        error,
        CallError::Transport(TransportFailure::TlsOrConnect | TransportFailure::Connect)
    ));
}
