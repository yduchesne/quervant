//! Real cross-process TCP + mTLS acceptance tests (N01–N19).
//!
//! Every scenario runs against an actual `RpcServer` in a distinct OS process
//! with runtime-generated PKI, reached over loopback with verified TLS. The only
//! ignored test is the child entry point, which each parent invokes explicitly.

mod rpc;

use std::time::Duration;

use prost::Message;
use quervant_distributed::rpc::{
    CallError, ClientConfig, ClientTlsMaterial, ProbeReader, RpcClient, RpcServer, ServerConfig,
    ServerError, ServerTlsMaterial, TransportFailure, wire,
};
use quervant_distributed::service::{
    ErrorCode, HeaderInput, ProbeEvent, ProbeInput, RequestId, ServiceRole,
};
use rpc::fixtures::{
    ChildFixture, ChildLimits, ENV_CHILD_DIR, ENV_SERVER_VARIANT, VARIANT_OK, VARIANT_WRONG_DNS,
    load_bindings,
};
use rpc::pki::TestPki;
use rpc::process::{ChildServer, Snapshot, StopOutcome, raw_channel};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

const ID_BYTE: u8 = 0x21;

// ---------------------------------------------------------------- child entry

/// The only ignored test in D01: the child server harness entry point.
#[test]
#[ignore = "D01 child server entry point, invoked explicitly by parent tests"]
fn d01_child_server() {
    let dir = std::env::var(ENV_CHILD_DIR).expect("QUERVANT_D01_CHILD_DIR is required");
    let limits = ChildLimits::from_env(|name| std::env::var(name).ok()).expect("child limits");
    let variant = std::env::var(ENV_SERVER_VARIANT).unwrap_or_else(|_| VARIANT_OK.to_owned());

    // Install the test-only collector once, before the multithreaded runtime, so
    // every production server worker thread is captured. This is a separate OS
    // test process, never the library or the parent harness.
    tracing::subscriber::set_global_default(rpc::trace_capture::TraceCapture::new())
        .expect("test-only trace collector must install exactly once");

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("child runtime");
    runtime.block_on(async move { run_child(dir, limits, &variant).await });
}

async fn run_child(dir: String, limits: ChildLimits, variant: &str) {
    use std::io::Write as _;

    let root = std::path::PathBuf::from(&dir);
    let server_cert = std::fs::read(if variant == VARIANT_WRONG_DNS {
        root.join("server_wrong_dns.pem")
    } else {
        root.join("server.pem")
    })
    .expect("server certificate");
    let server_key = std::fs::read(if variant == VARIANT_WRONG_DNS {
        root.join("server_wrong_dns.key")
    } else {
        root.join("server.key")
    })
    .expect("server key");
    let client_ca = std::fs::read(root.join("ca_a.pem")).expect("client CA");
    let bindings = load_bindings(&root.join("bindings.txt")).expect("binding inventory");

    let tls = ServerTlsMaterial::new(server_cert, server_key, client_ca).expect("server tls");
    let config = ServerConfig::new(tls, bindings, limits.to_rpc_limits()).expect("server config");
    let server = RpcServer::new(config).expect("server");
    let stats = server.stats_handle();
    let control_stats = stats.clone();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let port = listener.local_addr().expect("local addr").port();

    println!("D01_READY pid={} port={port}", std::process::id());
    std::io::stdout().flush().expect("flush readiness");

    let shutdown = CancellationToken::new();
    let control_shutdown = shutdown.clone();
    let stop_observed = std::sync::Arc::new(std::sync::OnceLock::new());
    let control_stop_observed = std::sync::Arc::clone(&stop_observed);
    let (control_tx, mut control_rx) = tokio::sync::mpsc::channel::<String>(4);
    std::thread::spawn(move || {
        use std::io::BufRead as _;
        let stdin = std::io::stdin();
        for line in stdin.lock().lines() {
            match line {
                Ok(line) => {
                    if control_tx.blocking_send(line).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    let control = tokio::spawn(async move {
        while let Some(line) = control_rx.recv().await {
            match line.trim() {
                "SNAPSHOT" => {
                    let snapshot = control_stats.snapshot();
                    println!(
                        "D01_STATS negotiate={} probe={} active_work={} active_producers={} peak_producers={} samples_enqueued={} samples_received={} completed={} deadline_stops={} cancelled_stops={} internal_stops={} active_connections={} peak_connections={}",
                        snapshot.negotiate_dispatched(),
                        snapshot.probe_dispatched(),
                        snapshot.active_work(),
                        snapshot.active_producers(),
                        snapshot.peak_active_producers(),
                        snapshot.samples_enqueued(),
                        snapshot.samples_received(),
                        snapshot.completed_producers(),
                        snapshot.deadline_stops(),
                        snapshot.cancelled_stops(),
                        snapshot.internal_stops(),
                        snapshot.active_connections(),
                        snapshot.peak_accepted_connections(),
                    );
                    std::io::stdout().flush().expect("flush stats");
                }
                "STOP" => {
                    let _ = control_stop_observed.set(tokio::time::Instant::now());
                    break;
                }
                _ => {}
            }
        }
        // Also record when the control pipe closes without a STOP line.
        let _ = control_stop_observed.set(tokio::time::Instant::now());
        control_shutdown.cancel();
    });

    let served = server.serve(listener, shutdown).await;
    control.abort();
    let snapshot = stats.snapshot();

    let (result, clean) = match &served {
        Ok(()) => ("ok", true),
        Err(ServerError::DrainTimeout) => ("drain_timeout", false),
        Err(ServerError::Transport) => ("transport", false),
        Err(ServerError::Tls) => ("tls", false),
        Err(ServerError::Lifecycle) => ("lifecycle", false),
    };
    let observed = stop_observed.get().copied();
    let elapsed_ms = observed
        .map(|start| u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0);
    let stop_seen = u8::from(observed.is_some());
    println!(
        "D01_STOPPED result={result} stop_seen={stop_seen} elapsed_ms={elapsed_ms} active_work={} active_producers={} completed={} cancelled_stops={} samples_enqueued={} samples_received={}",
        snapshot.active_work(),
        snapshot.active_producers(),
        snapshot.completed_producers(),
        snapshot.cancelled_stops(),
        snapshot.samples_enqueued(),
        snapshot.samples_received(),
    );
    std::io::stdout().flush().expect("flush stop");
    if clean {
        assert_eq!(snapshot.active_work(), 0, "no leaked work permits");
        assert_eq!(snapshot.active_producers(), 0, "no leaked producers");
    }
    // A deliberately observed `DrainTimeout` is a typed product outcome: the
    // sentinel above is already flushed and this assertion makes the child exit
    // non-zero so it can never be mistaken for a clean shutdown.
    assert!(clean, "child server reported {result}: {served:?}");
}

// ------------------------------------------------------------------- helpers

fn header() -> HeaderInput {
    HeaderInput {
        request_id: vec![ID_BYTE; 16],
        supported_versions: vec![2, 1],
        required_capabilities: vec![1],
        optional_capabilities: vec![2, 99],
        timeout_ms: 2_000,
    }
}

fn probe_header() -> HeaderInput {
    HeaderInput {
        request_id: vec![ID_BYTE; 16],
        supported_versions: vec![1],
        required_capabilities: vec![2],
        optional_capabilities: vec![],
        timeout_ms: 2_000,
    }
}

fn client_material(pki: &TestPki, principal: &str) -> ClientTlsMaterial {
    let leaf = pki.client(principal);
    ClientTlsMaterial::new(leaf.cert_pem(), leaf.key_pem(), pki.ca_a_pem(), "localhost")
        .expect("client material")
}

async fn connect(
    server: &ChildServer,
    pki: &TestPki,
    principal: &str,
) -> Result<RpcClient, CallError> {
    let config = ClientConfig::new(
        format!("https://127.0.0.1:{}", server.port),
        client_material(pki, principal),
    )
    .expect("client config");
    RpcClient::connect(config).await
}

const STATE_POLL_INTERVAL: Duration = Duration::from_millis(25);

async fn wait_for_snapshot(
    server: &mut ChildServer,
    budget: Duration,
    mut predicate: impl FnMut(&Snapshot) -> bool,
) -> Option<Snapshot> {
    let deadline = tokio::time::Instant::now() + budget;
    loop {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return None;
        }
        let remaining = deadline.saturating_duration_since(now);
        tokio::time::sleep(remaining.min(STATE_POLL_INTERVAL)).await;
        let snapshot = tokio::time::timeout_at(deadline, server.snapshot())
            .await
            .ok()?;
        if predicate(&snapshot) {
            return Some(snapshot);
        }
    }
}

fn domain_code(status: &tonic::Status) -> Option<u32> {
    if status.details().is_empty() {
        return None;
    }
    wire::ErrorDetail::decode(status.details())
        .ok()
        .map(|detail| detail.code)
}

fn error_detail_id(status: &tonic::Status) -> Option<Vec<u8>> {
    if status.details().is_empty() {
        return None;
    }
    wire::ErrorDetail::decode(status.details())
        .ok()
        .map(|detail| detail.request_id)
}

fn raw_header(id_byte: u8) -> wire::CallHeader {
    wire::CallHeader {
        request_id: vec![id_byte; 16],
        supported_versions: vec![1],
        required_capabilities: vec![1],
        optional_capabilities: vec![],
        timeout_ms: 2_000,
    }
}

async fn hold(client: &mut RpcClient) -> Result<ProbeReader, CallError> {
    client
        .probe_transport(
            HeaderInput {
                timeout_ms: 9_000,
                ..probe_header()
            },
            ProbeInput {
                sample_count: 128,
                sample_bytes: 1,
                interval_ms: 1_000,
            },
            Duration::from_secs(11),
        )
        .await
}

async fn raw_client(
    server: &ChildServer,
    pki: &TestPki,
    principal: &str,
) -> wire::internal_node_control_client::InternalNodeControlClient<tonic::transport::Channel> {
    let leaf = pki.client(principal);
    let channel = raw_channel(
        &pki.ca_a_pem(),
        &leaf.cert_pem(),
        &leaf.key_pem(),
        "localhost",
        server.addr(),
        65_536,
        262_144,
    )
    .await;
    wire::internal_node_control_client::InternalNodeControlClient::new(channel)
        .max_decoding_message_size(16_384)
        .max_encoding_message_size(32_768)
}

// ---------------------------------------------------------------- N01: happy

#[tokio::test]
async fn n01_negotiate_succeeds_for_every_coordination_role() {
    let fixture = ChildFixture::create();
    let mut server = ChildServer::spawn(&fixture, ChildLimits::default(), VARIANT_OK).await;
    assert_ne!(
        server.pid,
        std::process::id(),
        "child must be a distinct process"
    );

    for principal in ["coordinator", "aggregator", "indexing-coordinator"] {
        let mut client = connect(&server, fixture.pki(), principal)
            .await
            .expect("connect");
        let result = client
            .negotiate(header(), Duration::from_secs(4))
            .await
            .expect("negotiation");
        assert_eq!(result.selected_version(), 1);
        assert_eq!(result.supported_capabilities(), &[1, 2]);
        assert_eq!(result.enabled_capabilities(), &[1, 2]);
        assert_eq!(result.server_role(), ServiceRole::SearchNode);
        assert_eq!(
            result.request_id(),
            RequestId::new(&[ID_BYTE; 16]).expect("id")
        );
        let limits = result.limits();
        assert_eq!(limits.max_message_bytes(), 16_384);
        assert_eq!(limits.max_timeout_ms(), 10_000);
        assert_eq!(limits.max_probe_samples(), 128);
        assert_eq!(limits.max_sample_bytes(), 8_192);
        assert_eq!(limits.max_interval_ms(), 1_000);
        assert_eq!(limits.max_probe_payload_bytes(), 1_048_576);
    }

    let snapshot = server.snapshot().await;
    assert_eq!(snapshot.get("negotiate"), 3, "{:?}", snapshot.keys());
    assert_eq!(snapshot.get("active_work"), 0);
    let stopped = server.stop().await;
    assert_eq!(stopped.get("active_producers"), 0);
}

// ------------------------------------------------------- N02: certificate set

#[tokio::test]
async fn n02_untrusted_missing_and_expired_clients_never_reach_the_service() {
    let fixture = ChildFixture::create();
    let mut server = ChildServer::spawn(&fixture, ChildLimits::default(), VARIANT_OK).await;
    let pki = fixture.pki();

    // No client certificate at all.
    {
        use tonic::transport::{Certificate, ClientTlsConfig, Endpoint};
        let tls = ClientTlsConfig::new()
            .ca_certificate(Certificate::from_pem(pki.ca_a_pem()))
            .domain_name("localhost");
        let endpoint = Endpoint::from_shared(format!("https://127.0.0.1:{}", server.port))
            .expect("endpoint")
            .tls_config(tls)
            .expect("tls")
            .connect_timeout(Duration::from_secs(3));
        let mut client =
            match tokio::time::timeout(Duration::from_secs(3), endpoint.connect()).await {
                Ok(Ok(channel)) => {
                    wire::internal_node_control_client::InternalNodeControlClient::new(channel)
                }
                _ => {
                    // Failing the handshake up front is the expected outcome.
                    let snapshot = server.snapshot().await;
                    assert_eq!(snapshot.get("negotiate"), 0);
                    server.stop().await;
                    return;
                }
            };
        let result = client
            .negotiate(wire::NegotiateRequest {
                header: Some(raw_header(1)),
            })
            .await;
        assert!(result.is_err(), "missing client certificate must fail");
    }

    // Client signed by the untrusted CA.
    {
        let channel = raw_channel(
            &pki.ca_a_pem(),
            &pki.ca_b_leaf.cert_pem(),
            &pki.ca_b_leaf.key_pem(),
            "localhost",
            server.addr(),
            65_536,
            262_144,
        )
        .await;
        let mut client =
            wire::internal_node_control_client::InternalNodeControlClient::new(channel);
        let result = client
            .negotiate(wire::NegotiateRequest {
                header: Some(raw_header(2)),
            })
            .await;
        assert!(result.is_err(), "untrusted CA client must fail");
    }

    // Expired client certificate.
    {
        let channel = raw_channel(
            &pki.ca_a_pem(),
            &pki.expired.cert_pem(),
            &pki.expired.key_pem(),
            "localhost",
            server.addr(),
            65_536,
            262_144,
        )
        .await;
        let mut client =
            wire::internal_node_control_client::InternalNodeControlClient::new(channel);
        let result = client
            .negotiate(wire::NegotiateRequest {
                header: Some(raw_header(3)),
            })
            .await;
        assert!(result.is_err(), "expired client must fail");
    }

    // Certificate paired with the wrong private key: the TLS library rejects the
    // inconsistent identity while the configuration is built.
    {
        use tonic::transport::{Certificate, ClientTlsConfig, Endpoint, Identity};
        let tls = ClientTlsConfig::new()
            .ca_certificate(Certificate::from_pem(pki.ca_a_pem()))
            .identity(Identity::from_pem(
                pki.mismatched.cert_pem(),
                pki.mismatched.key_pem(),
            ))
            .domain_name("localhost");
        let built = Endpoint::from_shared(format!("https://127.0.0.1:{}", server.port))
            .expect("endpoint")
            .tls_config(tls);
        assert!(built.is_err(), "mismatched key must be rejected");
    }

    let snapshot = server.snapshot().await;
    assert_eq!(snapshot.get("negotiate"), 0, "no dispatch for rejected TLS");

    // A valid enrolled client still works.
    let mut client = connect(&server, pki, "coordinator").await.expect("connect");
    client
        .negotiate(header(), Duration::from_secs(4))
        .await
        .expect("valid negotiation after failures");
    let _ = server.stop().await;
}

// ------------------------------------------------ N03: identity vs. metadata

#[tokio::test]
async fn n03_role_comes_from_the_verified_leaf_not_from_metadata() {
    let fixture = ChildFixture::create();
    let mut server = ChildServer::spawn(&fixture, ChildLimits::default(), VARIANT_OK).await;
    let pki = fixture.pki();
    let mut client = raw_client(&server, pki, "search-node").await;

    // Valid CA-A leaf that is not enrolled.
    let unenrolled_channel = raw_channel(
        &pki.ca_a_pem(),
        &pki.unenrolled.cert_pem(),
        &pki.unenrolled.key_pem(),
        "localhost",
        server.addr(),
        65_536,
        262_144,
    )
    .await;
    let mut unenrolled =
        wire::internal_node_control_client::InternalNodeControlClient::new(unenrolled_channel);
    let mut request = tonic::Request::new(wire::NegotiateRequest {
        header: Some(raw_header(5)),
    });
    request
        .metadata_mut()
        .insert("principal", "coordinator".parse().expect("ascii"));
    request
        .metadata_mut()
        .insert("caller-role", "1".parse().expect("ascii"));
    let status = unenrolled
        .negotiate(request)
        .await
        .expect_err("unenrolled leaf must fail");
    assert_eq!(
        domain_code(&status),
        Some(ErrorCode::Unauthenticated.as_u32())
    );

    // Enrolled data-plane and publication roles are forbidden on both methods.
    for id in [6u8, 7] {
        let mut request = tonic::Request::new(wire::NegotiateRequest {
            header: Some(raw_header(id)),
        });
        request
            .metadata_mut()
            .insert("x-quervant-role", "1".parse().expect("ascii"));
        let status = client.negotiate(request).await.expect_err("forbidden role");
        assert_eq!(domain_code(&status), Some(ErrorCode::Forbidden.as_u32()));
        // Authorization precedes envelope validation, so no correlation id has
        // been validated yet and the detail legitimately carries none.
        let echoed = error_detail_id(&status);
        assert!(
            echoed.as_deref().is_none_or(<[u8]>::is_empty),
            "no unvalidated id may be echoed"
        );

        let status = client
            .probe_transport(wire::ProbeRequest {
                header: Some(wire::CallHeader {
                    required_capabilities: vec![2],
                    ..raw_header(id)
                }),
                sample_count: 1,
                sample_bytes: 1,
                interval_ms: 0,
            })
            .await
            .expect_err("forbidden role on probe");
        assert_eq!(domain_code(&status), Some(ErrorCode::Forbidden.as_u32()));
    }

    let mut publication = raw_client(&server, pki, "publication-authority").await;
    let status = publication
        .negotiate(wire::NegotiateRequest {
            header: Some(raw_header(8)),
        })
        .await
        .expect_err("publication authority is forbidden");
    assert_eq!(domain_code(&status), Some(ErrorCode::Forbidden.as_u32()));

    let snapshot = server.snapshot().await;
    assert_eq!(
        snapshot.get("negotiate"),
        0,
        "no dispatch for rejected roles"
    );
    assert_eq!(snapshot.get("active_work"), 0);
    let _ = server.stop().await;
}

// ------------------------------------------- N04: server trust and DNS binding

#[tokio::test]
async fn n04_client_rejects_wrong_ca_and_wrong_dns() {
    let fixture = ChildFixture::create();
    let pki = fixture.pki();

    // Untrusted server CA: connect with a trust root that did not sign the leaf.
    let mut wrong_ca = ChildServer::spawn(&fixture, ChildLimits::default(), VARIANT_OK).await;
    let fake_root = ClientTlsMaterial::new(
        pki.client("coordinator").cert_pem(),
        pki.client("coordinator").key_pem(),
        pki.ca_b_pem(),
        "localhost",
    )
    .expect("material");
    let config = ClientConfig::new(format!("https://127.0.0.1:{}", wrong_ca.port), fake_root)
        .expect("config");
    let error = RpcClient::connect(config)
        .await
        .expect_err("wrong trust root must fail");
    assert!(matches!(error, CallError::Transport(_)), "{error:?}");
    assert_eq!(wrong_ca.snapshot().await.get("negotiate"), 0);
    let _ = wrong_ca.stop().await;

    // Correct CA but a leaf that only carries an unrelated DNS SAN.
    let mut wrong_dns =
        ChildServer::spawn(&fixture, ChildLimits::default(), VARIANT_WRONG_DNS).await;
    let config = ClientConfig::new(
        format!("https://127.0.0.1:{}", wrong_dns.port),
        client_material(pki, "coordinator"),
    )
    .expect("config");
    let error = RpcClient::connect(config)
        .await
        .expect_err("wrong DNS SAN must fail");
    assert!(matches!(error, CallError::Transport(_)), "{error:?}");
    assert_eq!(wrong_dns.snapshot().await.get("negotiate"), 0);
    let _ = wrong_dns.stop().await;
}

// ------------------------------------------------------- N05: unknown RPC path

#[tokio::test]
async fn n05_unknown_and_administrative_paths_are_unimplemented() {
    let fixture = ChildFixture::create();
    let mut server = ChildServer::spawn(&fixture, ChildLimits::default(), VARIANT_OK).await;
    let pki = fixture.pki();
    let leaf = pki.client("coordinator");
    let channel = raw_channel(
        &pki.ca_a_pem(),
        &leaf.cert_pem(),
        &leaf.key_pem(),
        "localhost",
        server.addr(),
        65_536,
        262_144,
    )
    .await;

    for path in [
        "/quervant.internal.control.v1.InternalNodeControl/ExecuteShardPlan",
        "/quervant.internal.control.v1.InternalNodeControl/StreamShardResults",
        "/quervant.admin.v1.Admin/Shutdown",
    ] {
        let mut grpc = tonic::client::Grpc::new(channel.clone());
        grpc.ready().await.expect("ready");
        let codec =
            tonic_prost::ProstCodec::<wire::NegotiateRequest, wire::NegotiationReply>::default();
        let request = tonic::Request::new(wire::NegotiateRequest {
            header: Some(raw_header(9)),
        });
        let result: Result<tonic::Response<wire::NegotiationReply>, tonic::Status> = grpc
            .unary(
                request,
                tonic::codegen::http::uri::PathAndQuery::from_static(path),
                codec,
            )
            .await;
        let status = result.expect_err("unknown path");
        assert_eq!(status.code(), tonic::Code::Unimplemented, "{path}");
        assert_eq!(domain_code(&status), None, "no fabricated typed success");
    }

    let snapshot = server.snapshot().await;
    assert_eq!(snapshot.get("negotiate"), 0);
    let _ = server.stop().await;
}

// -------------------------------------- N06/N07: capability and probe gating

#[tokio::test]
async fn n06_unsupported_version_and_capability_are_rejected_before_dispatch() {
    let fixture = ChildFixture::create();
    let mut server = ChildServer::spawn(&fixture, ChildLimits::default(), VARIANT_OK).await;
    let pki = fixture.pki();
    let mut client = raw_client(&server, pki, "coordinator").await;

    let status = client
        .negotiate(wire::NegotiateRequest {
            header: Some(wire::CallHeader {
                supported_versions: vec![2],
                ..raw_header(10)
            }),
        })
        .await
        .expect_err("incompatible version");
    assert_eq!(
        domain_code(&status),
        Some(ErrorCode::IncompatibleProtocol.as_u32())
    );

    let status = client
        .negotiate(wire::NegotiateRequest {
            header: Some(wire::CallHeader {
                required_capabilities: vec![99],
                ..raw_header(11)
            }),
        })
        .await
        .expect_err("unsupported capability");
    assert_eq!(
        domain_code(&status),
        Some(ErrorCode::UnsupportedRequiredCapability.as_u32())
    );

    // Unknown optional capability is ignored; a version list including 1 works.
    let reply = client
        .negotiate(wire::NegotiateRequest {
            header: Some(wire::CallHeader {
                supported_versions: vec![2, 1],
                required_capabilities: vec![1],
                optional_capabilities: vec![99],
                ..raw_header(12)
            }),
        })
        .await
        .expect("negotiated")
        .into_inner();
    assert_eq!(reply.selected_version, 1);
    assert_eq!(reply.enabled_capabilities, vec![1]);

    let snapshot = server.snapshot().await;
    assert_eq!(
        snapshot.get("negotiate"),
        1,
        "only the accepted call dispatched"
    );
    assert_eq!(snapshot.get("probe"), 0);
    let _ = server.stop().await;
}

#[tokio::test]
async fn n07_probe_requires_capability_two_in_required_and_no_session() {
    let fixture = ChildFixture::create();
    let mut server = ChildServer::spawn(&fixture, ChildLimits::default(), VARIANT_OK).await;
    let pki = fixture.pki();

    // A prior negotiation grants nothing.
    let mut client = connect(&server, pki, "coordinator").await.expect("connect");
    client
        .negotiate(header(), Duration::from_secs(4))
        .await
        .expect("negotiate");

    let error = client
        .probe_transport(
            HeaderInput {
                required_capabilities: vec![1],
                ..probe_header()
            },
            ProbeInput {
                sample_count: 1,
                sample_bytes: 1,
                interval_ms: 0,
            },
            Duration::from_secs(4),
        )
        .await
        .expect_err("probe without required cap 2");
    assert_eq!(
        error.domain_code(),
        ErrorCode::UnsupportedRequiredCapability
    );

    let error = client
        .probe_transport(
            HeaderInput {
                required_capabilities: vec![99],
                ..probe_header()
            },
            ProbeInput {
                sample_count: 1,
                sample_bytes: 1,
                interval_ms: 0,
            },
            Duration::from_secs(4),
        )
        .await
        .expect_err("probe with unsupported required cap");
    assert_eq!(
        error.domain_code(),
        ErrorCode::UnsupportedRequiredCapability
    );

    // No prior negotiation is needed when version 1 and capability 2 are offered.
    let mut fresh = connect(&server, pki, "aggregator").await.expect("connect");
    let mut reader = fresh
        .probe_transport(
            probe_header(),
            ProbeInput {
                sample_count: 1,
                sample_bytes: 2,
                interval_ms: 0,
            },
            Duration::from_secs(6),
        )
        .await
        .expect("probe admitted");
    let mut events = 0;
    while let Some(event) = reader.next_event().await.expect("event") {
        events += 1;
        if matches!(event, ProbeEvent::End { .. }) {
            break;
        }
    }
    assert_eq!(events, 3, "start, one sample, end");

    let snapshot = server.snapshot().await;
    assert_eq!(snapshot.get("probe"), 1);
    assert_eq!(snapshot.get("negotiate"), 1);
    let _ = server.stop().await;
}

// ------------------------------------------------- N08: malformed envelopes

#[tokio::test]
async fn n08_malformed_envelopes_are_rejected_without_dispatch() {
    let fixture = ChildFixture::create();
    let limits = ChildLimits {
        max_probe_payload_bytes: 1_024,
        ..ChildLimits::default()
    };
    let mut server = ChildServer::spawn(&fixture, limits, VARIANT_OK).await;
    let pki = fixture.pki();
    let mut client = raw_client(&server, pki, "coordinator").await;

    let cases: Vec<(&str, Option<wire::CallHeader>)> = vec![
        ("missing header", None),
        (
            "id 15",
            Some(wire::CallHeader {
                request_id: vec![1u8; 15],
                ..raw_header(20)
            }),
        ),
        (
            "id 17",
            Some(wire::CallHeader {
                request_id: vec![1u8; 17],
                ..raw_header(21)
            }),
        ),
        (
            "zero id",
            Some(wire::CallHeader {
                request_id: vec![0u8; 16],
                ..raw_header(22)
            }),
        ),
        (
            "duplicate cap",
            Some(wire::CallHeader {
                required_capabilities: vec![1, 1],
                ..raw_header(23)
            }),
        ),
        (
            "overlap",
            Some(wire::CallHeader {
                required_capabilities: vec![1],
                optional_capabilities: vec![1],
                ..raw_header(24)
            }),
        ),
        (
            "zero cap",
            Some(wire::CallHeader {
                required_capabilities: vec![0],
                ..raw_header(25)
            }),
        ),
        (
            "nine versions",
            Some(wire::CallHeader {
                supported_versions: vec![1, 2, 3, 4, 5, 6, 7, 8, 9],
                ..raw_header(26)
            }),
        ),
        (
            "seventeen caps",
            Some(wire::CallHeader {
                required_capabilities: vec![1],
                optional_capabilities: (10..26).collect(),
                ..raw_header(27)
            }),
        ),
        (
            "timeout zero",
            Some(wire::CallHeader {
                timeout_ms: 0,
                ..raw_header(28)
            }),
        ),
        (
            "timeout too large",
            Some(wire::CallHeader {
                timeout_ms: 10_001,
                ..raw_header(29)
            }),
        ),
    ];

    for (name, header) in cases {
        let status = client
            .negotiate(wire::NegotiateRequest { header })
            .await
            .unwrap_err();
        assert_eq!(
            domain_code(&status),
            Some(ErrorCode::InvalidRequest.as_u32()),
            "{name}"
        );
    }

    // Shape/product rejections on the probe path.
    let status = client
        .probe_transport(wire::ProbeRequest {
            header: Some(wire::CallHeader {
                required_capabilities: vec![2],
                ..raw_header(30)
            }),
            sample_count: 0,
            sample_bytes: 1,
            interval_ms: 0,
        })
        .await
        .unwrap_err();
    assert_eq!(
        domain_code(&status),
        Some(ErrorCode::InvalidRequest.as_u32())
    );

    let status = client
        .probe_transport(wire::ProbeRequest {
            header: Some(wire::CallHeader {
                required_capabilities: vec![2],
                ..raw_header(31)
            }),
            sample_count: 1,
            sample_bytes: 1_025,
            interval_ms: 0,
        })
        .await
        .unwrap_err();
    assert_eq!(
        domain_code(&status),
        Some(ErrorCode::ResourceExhausted.as_u32()),
        "lowered payload budget"
    );

    let snapshot = server.snapshot().await;
    assert_eq!(snapshot.get("negotiate"), 0, "no rejected call dispatched");
    assert_eq!(snapshot.get("probe"), 0);

    // A good request afterwards still works.
    let mut good = raw_client(&server, pki, "coordinator").await;
    good.negotiate(wire::NegotiateRequest {
        header: Some(raw_header(32)),
    })
    .await
    .expect("good request");
    let _ = server.stop().await;
}

// ---------------------------------------------------------- N09: overload

#[tokio::test]
async fn n09_overload_does_not_mask_capability_rejection() {
    let fixture = ChildFixture::create();
    let limits = ChildLimits {
        max_active: 1,
        per_principal: 1,
        ..ChildLimits::default()
    };
    let mut server = ChildServer::spawn(&fixture, limits, VARIANT_OK).await;
    let pki = fixture.pki();

    let mut holder = connect(&server, pki, "coordinator").await.expect("connect");
    let mut reader = holder
        .probe_transport(
            HeaderInput {
                timeout_ms: 10_000,
                ..probe_header()
            },
            ProbeInput {
                sample_count: 128,
                sample_bytes: 1,
                interval_ms: 1_000,
            },
            Duration::from_secs(12),
        )
        .await
        .expect("admitted");
    assert!(matches!(
        reader.next_event().await.expect("start"),
        Some(ProbeEvent::Start { .. })
    ));
    assert_eq!(server.snapshot().await.get("active_work"), 1);

    // A structurally valid but unsupported request on a second connection must
    // report the capability rejection, not the full work pool.
    let mut rejected = raw_client(&server, pki, "aggregator").await;
    let status = rejected
        .negotiate(wire::NegotiateRequest {
            header: Some(wire::CallHeader {
                required_capabilities: vec![99],
                ..raw_header(40)
            }),
        })
        .await
        .unwrap_err();
    assert_eq!(
        domain_code(&status),
        Some(ErrorCode::UnsupportedRequiredCapability.as_u32())
    );

    // A valid call now hits the full pool.
    let error = rejected
        .negotiate(wire::NegotiateRequest {
            header: Some(raw_header(41)),
        })
        .await
        .unwrap_err();
    assert_eq!(
        domain_code(&error),
        Some(ErrorCode::ResourceExhausted.as_u32())
    );

    drop(reader);
    drop(holder);
    assert!(
        wait_for_snapshot(&mut server, Duration::from_millis(2_500), |snapshot| {
            snapshot.get("active_work") == 0
        })
        .await
        .is_some(),
        "permits must be restored after the stream is dropped"
    );

    let mut client = connect(&server, pki, "aggregator").await.expect("connect");
    client
        .negotiate(header(), Duration::from_secs(4))
        .await
        .expect("capacity recovered");
    let _ = server.stop().await;
}

// ------------------------------------------------------ N10: message ceiling

#[tokio::test]
async fn n10_message_size_boundary_is_enforced_by_the_server() {
    let fixture = ChildFixture::create();
    let mut server = ChildServer::spawn(&fixture, ChildLimits::default(), VARIANT_OK).await;
    let pki = fixture.pki();
    let mut client = raw_client(&server, pki, "coordinator").await;

    // Grow the invalid request id until the encoded message hits the exact limit
    // and one byte more.
    let build = |id_len: usize, extra: usize| wire::NegotiateRequest {
        header: Some(wire::CallHeader {
            request_id: vec![0x5a; id_len],
            supported_versions: vec![1],
            required_capabilities: vec![1],
            // Unknown optional capabilities are ignored semantically but give
            // one-byte size granularity for this boundary probe.
            optional_capabilities: (10..10 + extra as u32).collect(),
            timeout_ms: 2_000,
        }),
    };
    let mut exact = None;
    let mut over = None;
    for id_len in 1..17_000usize {
        for extra in 0..=15usize {
            match build(id_len, extra).encoded_len() {
                16_384 if exact.is_none() => exact = Some((id_len, extra)),
                16_385 if over.is_none() => over = Some((id_len, extra)),
                _ => {}
            }
        }
        if exact.is_some() && over.is_some() {
            break;
        }
    }
    let (exact_len, exact_extra) = exact.expect("exactly-limit request is constructible");
    let (over_len, over_extra) = over.expect("one-over request is constructible");
    assert_eq!(build(exact_len, exact_extra).encoded_len(), 16_384);
    assert_eq!(build(over_len, over_extra).encoded_len(), 16_385);

    // Exactly at the ceiling: the application validator sees it and rejects the id.
    let status = client
        .negotiate(build(exact_len, exact_extra))
        .await
        .expect_err("invalid id at the exact limit");
    assert_eq!(
        domain_code(&status),
        Some(ErrorCode::InvalidRequest.as_u32()),
        "application typed rejection at the exact limit"
    );

    // One byte over: the transport rejects before the application.
    let status = client
        .negotiate(build(over_len, over_extra))
        .await
        .expect_err("over the ceiling");
    assert_eq!(
        domain_code(&status),
        None,
        "one-over must be a transport rejection, got {:?}",
        status.code()
    );

    let snapshot = server.snapshot().await;
    assert_eq!(snapshot.get("negotiate"), 0, "no dispatch for either");

    // A normal request still works afterwards.
    client
        .negotiate(wire::NegotiateRequest {
            header: Some(raw_header(42)),
        })
        .await
        .expect("valid request after boundary");
    let _ = server.stop().await;
}

// --------------------------------------------------- N11: transcript fidelity

#[tokio::test]
async fn n11_transcript_is_exact_and_maximum_shape_is_bounded() {
    let fixture = ChildFixture::create();
    let mut server = ChildServer::spawn(&fixture, ChildLimits::default(), VARIANT_OK).await;
    let pki = fixture.pki();
    let mut client = connect(&server, pki, "coordinator").await.expect("connect");

    let mut reader = client
        .probe_transport(
            probe_header(),
            ProbeInput {
                sample_count: 3,
                sample_bytes: 17,
                interval_ms: 0,
            },
            Duration::from_secs(6),
        )
        .await
        .expect("probe admitted");

    let mut sequences = Vec::new();
    let mut end = None;
    while let Some(event) = reader.next_event().await.expect("event") {
        match event {
            ProbeEvent::Start {
                negotiated,
                sample_count,
                sample_bytes,
                interval_ms,
            } => {
                assert_eq!(negotiated.selected_version(), 1);
                assert_eq!((sample_count, sample_bytes, interval_ms), (3, 17, 0));
                sequences.push(0);
            }
            ProbeEvent::Sample { sequence, data } => {
                assert_eq!(data.len(), 17);
                let expected = u8::try_from(sequence % 251).expect("byte");
                assert!(data.iter().all(|byte| *byte == expected));
                sequences.push(sequence);
            }
            ProbeEvent::End {
                sequence,
                emitted_samples,
                payload_bytes,
            } => {
                sequences.push(sequence);
                end = Some((emitted_samples, payload_bytes));
            }
        }
    }
    assert_eq!(sequences, vec![0, 1, 2, 3, 4]);
    assert_eq!(end, Some((3, 51)));
    assert!(reader.is_complete());
    assert!(reader.next_event().await.expect("terminal").is_none());

    // Maximum shape, consumed incrementally.
    let mut reader = client
        .probe_transport(
            probe_header(),
            ProbeInput {
                sample_count: 128,
                sample_bytes: 8_192,
                interval_ms: 0,
            },
            Duration::from_secs(12),
        )
        .await
        .expect("maximum probe admitted");
    let mut samples = 0u32;
    let mut total = 0u64;
    while let Some(event) = reader.next_event().await.expect("event") {
        match event {
            ProbeEvent::Sample { data, .. } => {
                samples += 1;
                total += data.len() as u64;
            }
            ProbeEvent::End { payload_bytes, .. } => assert_eq!(payload_bytes, 1_048_576),
            ProbeEvent::Start { .. } => {}
        }
    }
    assert_eq!(samples, 128);
    assert_eq!(total, 1_048_576);

    let snapshot = server.snapshot().await;
    assert_eq!(snapshot.get("probe"), 2);
    assert_eq!(snapshot.get("completed"), 2);
    assert_eq!(snapshot.get("active_producers"), 0);
    let _ = server.stop().await;
}

// --------------------------------------------- N12: real slow consumer bounds

#[tokio::test]
async fn n12_slow_consumer_does_not_materialize_the_transcript() {
    let fixture = ChildFixture::create();
    let limits = ChildLimits {
        max_timeout_ms: 2_000,
        ..ChildLimits::default()
    };
    let mut server = ChildServer::spawn(&fixture, limits, VARIANT_OK).await;
    let pki = fixture.pki();

    let leaf = pki.client("coordinator");
    let config = ClientConfig::new(
        format!("https://127.0.0.1:{}", server.port),
        ClientTlsMaterial::new(leaf.cert_pem(), leaf.key_pem(), pki.ca_a_pem(), "localhost")
            .expect("material"),
    )
    .expect("config")
    .with_lowered_windows(16_384, 32_768)
    .expect("lowered windows");
    let mut client = RpcClient::connect(config).await.expect("connect");

    let mut reader = client
        .probe_transport(
            HeaderInput {
                timeout_ms: 2_000,
                ..probe_header()
            },
            ProbeInput {
                sample_count: 128,
                sample_bytes: 8_192,
                interval_ms: 0,
            },
            Duration::from_secs(6),
        )
        .await
        .expect("admitted");

    // Read only Start, then stop consuming.
    assert!(matches!(
        reader.next_event().await.expect("start"),
        Some(ProbeEvent::Start { .. })
    ));

    // The producer must terminate on the server budget even without demand.
    assert!(
        wait_for_snapshot(&mut server, Duration::from_millis(5_000), |snapshot| {
            snapshot.get("active_work") == 0 && snapshot.get("active_producers") == 0
        })
        .await
        .is_some(),
        "producer must release work at its deadline"
    );
    let snapshot = server.snapshot().await;
    assert!(
        snapshot.get("samples_enqueued") < 128,
        "the whole transcript must not be produced, got {}",
        snapshot.get("samples_enqueued")
    );

    // Resuming consumption must end in an error, never a validated End.
    let mut saw_end = false;
    let mut error = None;
    loop {
        match reader.next_event().await {
            Ok(Some(ProbeEvent::End { .. })) => saw_end = true,
            Ok(Some(_)) => {}
            Ok(None) => break,
            Err(failure) => {
                error = Some(failure);
                break;
            }
        }
    }
    assert!(
        !saw_end,
        "a deadline-truncated transcript must not report End"
    );
    assert!(error.is_some(), "terminal error expected");

    // The service is still healthy.
    let mut client = connect(&server, pki, "coordinator").await.expect("connect");
    client
        .negotiate(header(), Duration::from_secs(4))
        .await
        .expect("valid call after backpressure");
    let _ = server.stop().await;
}

// ------------------------------------------------------- N13: concurrency caps

#[tokio::test]
async fn n13_per_principal_and_global_limits_are_restored() {
    let fixture = ChildFixture::create();
    let limits = ChildLimits {
        max_active: 2,
        per_principal: 1,
        ..ChildLimits::default()
    };
    let mut server = ChildServer::spawn(&fixture, limits, VARIANT_OK).await;
    let pki = fixture.pki();

    let mut first = connect(&server, pki, "coordinator").await.expect("connect");
    let mut second = connect(&server, pki, "aggregator").await.expect("connect");

    let mut reader_one = hold(&mut first).await.expect("first admitted");
    assert!(matches!(
        reader_one.next_event().await.expect("start"),
        Some(ProbeEvent::Start { .. })
    ));
    let mut reader_two = hold(&mut second).await.expect("second admitted");
    assert!(matches!(
        reader_two.next_event().await.expect("start"),
        Some(ProbeEvent::Start { .. })
    ));

    // Same principal again: per-principal limit.
    let mut extra = connect(&server, pki, "coordinator").await.expect("connect");
    let error = hold(&mut extra).await.expect_err("per-principal limit");
    assert_eq!(error.domain_code(), ErrorCode::ResourceExhausted);

    // Third distinct principal: global limit.
    let mut third = connect(&server, pki, "indexing-coordinator")
        .await
        .expect("connect");
    let error = hold(&mut third).await.expect_err("global limit");
    assert_eq!(error.domain_code(), ErrorCode::ResourceExhausted);
    assert_eq!(server.snapshot().await.get("probe"), 2);

    drop(reader_one);
    drop(first);
    assert!(
        wait_for_snapshot(&mut server, Duration::from_millis(2_500), |snapshot| {
            snapshot.get("active_work") < 2
        })
        .await
        .is_some(),
        "dropping a reader releases its permit"
    );
    hold(&mut extra)
        .await
        .expect("previously rejected principal now admits");

    drop(reader_two);
    drop(second);
    drop(extra);
    assert!(
        wait_for_snapshot(&mut server, Duration::from_millis(2_500), |snapshot| {
            snapshot.get("active_work") == 0
        })
        .await
        .is_some(),
        "all permits restored"
    );
    let stopped = server.stop().await;
    assert_eq!(stopped.get("active_work"), 0);
    assert_eq!(stopped.get("active_producers"), 0);
}

// --------------------------------------------------------- N14: server budget

#[tokio::test]
async fn n14_server_deadline_terminates_an_active_stream() {
    let fixture = ChildFixture::create();
    let mut server = ChildServer::spawn(&fixture, ChildLimits::default(), VARIANT_OK).await;
    let pki = fixture.pki();
    let mut client = connect(&server, pki, "coordinator").await.expect("connect");

    let mut reader = client
        .probe_transport(
            HeaderInput {
                timeout_ms: 300,
                ..probe_header()
            },
            ProbeInput {
                sample_count: 2,
                sample_bytes: 4,
                interval_ms: 1_000,
            },
            Duration::from_secs(6),
        )
        .await
        .expect("admitted");

    assert!(matches!(
        reader.next_event().await.expect("start"),
        Some(ProbeEvent::Start { .. })
    ));
    assert!(matches!(
        reader.next_event().await.expect("sample"),
        Some(ProbeEvent::Sample { sequence: 1, .. })
    ));

    let started = std::time::Instant::now();
    let mut terminal = None;
    loop {
        match reader.next_event().await {
            Ok(Some(ProbeEvent::End { .. })) => panic!("no End after a deadline stop"),
            Ok(Some(_)) => {}
            Ok(None) => break,
            Err(failure) => {
                terminal = Some(failure);
                break;
            }
        }
    }
    let terminal = terminal.expect("terminal error");
    assert_eq!(terminal.domain_code(), ErrorCode::DeadlineExceeded);
    assert!(
        started.elapsed() <= Duration::from_secs(5),
        "server budget must win within a generous watchdog"
    );

    let snapshot = server.snapshot().await;
    assert_eq!(snapshot.get("active_work"), 0);
    assert_eq!(snapshot.get("active_producers"), 0);

    let mut client = connect(&server, pki, "coordinator").await.expect("connect");
    client
        .negotiate(header(), Duration::from_secs(4))
        .await
        .expect("valid call after deadline");
    let _ = server.stop().await;
}

// --------------------------------------------------------- N15: client budget

#[tokio::test]
async fn n15_client_deadline_and_explicit_drop_cancel_the_stream() {
    let fixture = ChildFixture::create();
    let mut server = ChildServer::spawn(&fixture, ChildLimits::default(), VARIANT_OK).await;
    let pki = fixture.pki();
    let mut client = connect(&server, pki, "coordinator").await.expect("connect");

    // A shorter caller budget than the body budget must not be reset per frame.
    let mut reader = client
        .probe_transport(
            HeaderInput {
                timeout_ms: 5_000,
                ..probe_header()
            },
            ProbeInput {
                sample_count: 8,
                sample_bytes: 4,
                interval_ms: 1_000,
            },
            Duration::from_millis(400),
        )
        .await
        .expect("admitted");
    assert!(matches!(
        reader.next_event().await.expect("start"),
        Some(ProbeEvent::Start { .. })
    ));
    let mut terminal = None;
    loop {
        match reader.next_event().await {
            Ok(Some(ProbeEvent::End { .. })) => panic!("caller deadline must not yield End"),
            Ok(Some(_)) => {}
            Ok(None) => break,
            Err(failure) => {
                terminal = Some(failure);
                break;
            }
        }
    }
    assert!(terminal.is_some(), "caller deadline must surface");

    // Explicit drop well before the server budget: cancellation, not completion.
    let mut reader = client
        .probe_transport(
            HeaderInput {
                timeout_ms: 8_000,
                ..probe_header()
            },
            ProbeInput {
                sample_count: 64,
                sample_bytes: 2,
                interval_ms: 1_000,
            },
            Duration::from_secs(10),
        )
        .await
        .expect("admitted");
    assert!(matches!(
        reader.next_event().await.expect("start"),
        Some(ProbeEvent::Start { .. })
    ));
    drop(reader);

    assert!(
        wait_for_snapshot(&mut server, Duration::from_millis(3_000), |snapshot| {
            snapshot.get("cancelled_stops") >= 1 && snapshot.get("active_work") == 0
        })
        .await
        .is_some(),
        "explicit drop must cancel the producer"
    );

    let mut client = connect(&server, pki, "coordinator").await.expect("connect");
    client
        .negotiate(header(), Duration::from_secs(4))
        .await
        .expect("valid call after cancellation");
    let _ = server.stop().await;
}

// ---------------------------------------------- N16: crash and graceful stop

#[tokio::test]
async fn n16_child_crash_is_a_transport_failure_without_retry() {
    let fixture = ChildFixture::create();
    let server = ChildServer::spawn(&fixture, ChildLimits::default(), VARIANT_OK).await;
    let pki = fixture.pki();
    let mut client = connect(&server, pki, "coordinator").await.expect("connect");

    let mut reader = client
        .probe_transport(
            HeaderInput {
                timeout_ms: 9_000,
                ..probe_header()
            },
            ProbeInput {
                sample_count: 128,
                sample_bytes: 4,
                interval_ms: 1_000,
            },
            Duration::from_secs(11),
        )
        .await
        .expect("admitted");
    assert!(matches!(
        reader.next_event().await.expect("start"),
        Some(ProbeEvent::Start { .. })
    ));

    let killed = server.kill().await;
    assert_ne!(killed, std::process::id());

    let mut saw_end = false;
    let mut failed = false;
    loop {
        match reader.next_event().await {
            Ok(Some(ProbeEvent::End { .. })) => saw_end = true,
            Ok(Some(_)) => {}
            Ok(None) => break,
            Err(_) => {
                failed = true;
                break;
            }
        }
    }
    assert!(!saw_end, "a killed server must never yield a validated End");
    assert!(failed, "a killed server must surface a failure");

    // A fresh child with the same fixture accepts a valid call; nothing replays.
    let fresh = ChildServer::spawn(&fixture, ChildLimits::default(), VARIANT_OK).await;
    let mut client = connect(&fresh, pki, "coordinator").await.expect("connect");
    client
        .negotiate(header(), Duration::from_secs(4))
        .await
        .expect("new child works");
    let _ = fresh.stop().await;
}

#[tokio::test]
async fn n16_graceful_stop_with_an_active_probe_is_not_a_success() {
    let fixture = ChildFixture::create();
    let server = ChildServer::spawn(&fixture, ChildLimits::default(), VARIANT_OK).await;
    let pki = fixture.pki();
    let mut client = connect(&server, pki, "coordinator").await.expect("connect");

    let mut reader = client
        .probe_transport(
            HeaderInput {
                timeout_ms: 9_000,
                ..probe_header()
            },
            ProbeInput {
                sample_count: 128,
                sample_bytes: 4,
                interval_ms: 1_000,
            },
            Duration::from_secs(11),
        )
        .await
        .expect("admitted");
    assert!(matches!(
        reader.next_event().await.expect("start"),
        Some(ProbeEvent::Start { .. })
    ));

    let stopped = server.stop().await;
    assert_eq!(stopped.get("active_work"), 0);
    assert_eq!(stopped.get("active_producers"), 0);

    let mut saw_end = false;
    let mut failed = false;
    loop {
        match reader.next_event().await {
            Ok(Some(ProbeEvent::End { .. })) => saw_end = true,
            Ok(Some(_)) => {}
            Ok(None) => break,
            Err(_) => {
                failed = true;
                break;
            }
        }
    }
    assert!(!saw_end, "shutdown must not complete the transcript");
    assert!(failed, "shutdown must surface a terminal failure");
}

// ------------------------------------------------------ N17: connection cap

#[tokio::test]
async fn n17_connection_cap_bounds_accepted_handshakes() {
    let fixture = ChildFixture::create();
    let limits = ChildLimits {
        max_connections: 2,
        ..ChildLimits::default()
    };
    let mut server = ChildServer::spawn(&fixture, limits, VARIANT_OK).await;
    let pki = fixture.pki();

    let mut first = connect(&server, pki, "coordinator").await.expect("first");
    first
        .negotiate(header(), Duration::from_secs(4))
        .await
        .expect("first negotiates");
    let mut second = connect(&server, pki, "aggregator").await.expect("second");
    second
        .negotiate(header(), Duration::from_secs(4))
        .await
        .expect("second negotiates");
    assert!(server.snapshot().await.get("peak_connections") <= 2);

    let third =
        tokio::time::timeout(Duration::from_secs(6), connect(&server, pki, "coordinator")).await;
    match third {
        Err(_) => {}
        Ok(Err(_)) => {}
        Ok(Ok(mut client)) => {
            let error = client
                .negotiate(header(), Duration::from_secs(3))
                .await
                .expect_err("third connection must not be served");
            assert!(error.domain_code() != ErrorCode::InvalidRequest);
        }
    }
    assert!(
        server.snapshot().await.get("peak_connections") <= 2,
        "the accepted connection ceiling must hold"
    );

    drop(first);
    assert!(
        wait_for_snapshot(&mut server, Duration::from_millis(3_000), |snapshot| {
            snapshot.get("active_connections") <= 1
        })
        .await
        .is_some(),
        "dropping a channel frees its slot"
    );
    let mut replacement = connect(&server, pki, "coordinator")
        .await
        .expect("replacement");
    replacement
        .negotiate(header(), Duration::from_secs(4))
        .await
        .expect("replacement negotiates");

    drop(second);
    drop(replacement);
    let _ = server.stop().await;
}

#[tokio::test]
async fn n17_idle_tcp_peer_is_released_by_the_handshake_timeout() {
    let fixture = ChildFixture::create();
    let limits = ChildLimits {
        max_connections: 1,
        ..ChildLimits::default()
    };
    let mut server = ChildServer::spawn(&fixture, limits, VARIANT_OK).await;
    let pki = fixture.pki();

    // Negative observation: a fresh server already reports zero active
    // connections, so zero alone cannot prove the idle peer was admitted and
    // later released. The monotonic peak proves admission happened first.
    let baseline = server.snapshot().await;
    assert_eq!(baseline.get("active_connections"), 0);
    assert_eq!(baseline.get("peak_connections"), 0);
    let admitted_then_released = |snapshot: &Snapshot| {
        snapshot.get("peak_connections") == 1 && snapshot.get("active_connections") == 0
    };
    assert!(!admitted_then_released(&baseline));

    // Occupy the single slot with a peer that never performs a TLS handshake.
    let mut idle = tokio::net::TcpStream::connect(server.addr())
        .await
        .expect("raw tcp");
    idle.write_all(b"\x16\x03\x01")
        .await
        .expect("write partial");

    // The handshake timeout must admit and then release the slot within the
    // existing single six-second watchdog.
    let released = wait_for_snapshot(
        &mut server,
        Duration::from_millis(6_000),
        admitted_then_released,
    )
    .await
    .expect("handshake timeout must admit and release the connection slot");
    assert_eq!(released.get("peak_connections"), 1);
    assert_eq!(released.get("active_connections"), 0);

    let mut client = connect(&server, pki, "coordinator").await.expect("connect");
    client
        .negotiate(header(), Duration::from_secs(4))
        .await
        .expect("valid TLS client after the idle peer");
    drop(idle);
    let _ = server.stop().await;
}

// ------------------------------------------------ N18: per-connection streams

#[tokio::test]
async fn n18_per_connection_stream_limit_bounds_open_probes() {
    let fixture = ChildFixture::create();
    let limits = ChildLimits {
        max_active: 32,
        per_principal: 32,
        ..ChildLimits::default()
    };
    let mut server = ChildServer::spawn(&fixture, limits, VARIANT_OK).await;
    let pki = fixture.pki();
    let mut client = connect(&server, pki, "coordinator").await.expect("connect");

    let mut readers = Vec::new();
    for _ in 0..8 {
        let mut reader = client
            .probe_transport(
                HeaderInput {
                    timeout_ms: 9_000,
                    ..probe_header()
                },
                ProbeInput {
                    sample_count: 128,
                    sample_bytes: 1,
                    interval_ms: 1_000,
                },
                Duration::from_secs(11),
            )
            .await
            .expect("admitted");
        assert!(matches!(
            reader.next_event().await.expect("start"),
            Some(ProbeEvent::Start { .. })
        ));
        readers.push(reader);
    }
    assert_eq!(server.snapshot().await.get("probe"), 8);

    // The ninth stream on the same connection must not dispatch.
    let ninth = client
        .probe_transport(
            HeaderInput {
                timeout_ms: 300,
                ..probe_header()
            },
            ProbeInput {
                sample_count: 1,
                sample_bytes: 1,
                interval_ms: 0,
            },
            Duration::from_millis(300),
        )
        .await;
    match ninth {
        Ok(mut reader) => {
            let mut end = false;
            loop {
                match reader.next_event().await {
                    Ok(Some(ProbeEvent::End { .. })) => end = true,
                    Ok(Some(_)) => {}
                    Ok(None) => break,
                    Err(_) => break,
                }
            }
            assert!(
                !end,
                "the ninth concurrent stream must not complete successfully"
            );
        }
        Err(error) => {
            assert_ne!(error.domain_code(), ErrorCode::InvalidRequest);
        }
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        server.snapshot().await.get("probe"),
        8,
        "no dispatch beyond the per-connection stream ceiling"
    );

    drop(readers.pop());
    assert!(
        wait_for_snapshot(&mut server, Duration::from_millis(3_000), |snapshot| {
            snapshot.get("active_work") < 8
        })
        .await
        .is_some(),
        "releasing a stream frees per-connection capacity"
    );

    drop(readers);
    drop(client);
    assert!(
        wait_for_snapshot(&mut server, Duration::from_millis(5_000), |snapshot| {
            snapshot.get("active_work") == 0
        })
        .await
        .is_some(),
        "all work released"
    );
    let _ = server.stop().await;
}

// ----------------------------------------------------------- N19: redaction

#[tokio::test]
async fn n19_diagnostics_and_outputs_never_leak_secrets() {
    let fixture = ChildFixture::create();
    let server = ChildServer::spawn(&fixture, ChildLimits::default(), VARIANT_OK).await;
    let pki = fixture.pki();
    let mut client = connect(&server, pki, "coordinator").await.expect("connect");

    client
        .negotiate(header(), Duration::from_secs(4))
        .await
        .expect("negotiate");
    let mut reader = client
        .probe_transport(
            HeaderInput {
                required_capabilities: vec![2],
                request_id: vec![0x7eu8; 16],
                ..probe_header()
            },
            ProbeInput {
                sample_count: 2,
                sample_bytes: 3,
                interval_ms: 0,
            },
            Duration::from_secs(6),
        )
        .await
        .expect("probe");
    while let Some(event) = reader.next_event().await.expect("event") {
        if matches!(event, ProbeEvent::End { .. }) {
            break;
        }
    }

    // A spoofed metadata attempt is rejected and must not be echoed.
    let mut spoof = raw_client(&server, pki, "search-node").await;
    let mut request = tonic::Request::new(wire::NegotiateRequest {
        header: Some(raw_header(0x55)),
    });
    request
        .metadata_mut()
        .insert("principal", rpc::pki::SECRET_MARKER.parse().expect("ascii"));
    request.metadata_mut().insert(
        "x-quervant-role",
        rpc::pki::SECRET_MARKER.parse().expect("ascii"),
    );
    let status = spoof.negotiate(request).await.expect_err("forbidden");
    assert!(
        !status.message().contains(rpc::pki::SECRET_MARKER),
        "status text must be fixed"
    );
    assert!(!format!("{status:?}").contains(rpc::pki::SECRET_MARKER));

    let stopped = server.stop().await;
    assert_eq!(stopped.get("active_work"), 0);
}

#[tokio::test]
async fn n19_child_output_contains_no_key_material_or_marker() {
    let fixture = ChildFixture::create();
    let server = ChildServer::spawn(&fixture, ChildLimits::default(), VARIANT_OK).await;
    let pki = fixture.pki();
    let mut client = connect(&server, pki, "coordinator").await.expect("connect");
    client
        .negotiate(header(), Duration::from_secs(4))
        .await
        .expect("negotiate");
    server.stop().await;

    // Re-run a child only to inspect its captured stderr.
    let server = ChildServer::spawn(&fixture, ChildLimits::default(), VARIANT_OK).await;
    let mut client = connect(&server, pki, "coordinator").await.expect("connect");
    client
        .negotiate(header(), Duration::from_secs(4))
        .await
        .expect("negotiate");
    let transcript = server.transcript().join("\n");
    let (_stopped, stderr) = server.stop_with_stderr().await;

    for forbidden in [
        "PRIVATE KEY",
        "BEGIN CERTIFICATE",
        rpc::pki::SECRET_MARKER,
        "coordinator",
    ] {
        assert!(
            !stderr.contains(forbidden),
            "stderr must not contain {forbidden:?}"
        );
        assert!(
            !transcript.contains(forbidden),
            "stdout protocol lines must not contain {forbidden:?}"
        );
    }
}

// ===========================================================================
// F1 additions: stalled shutdown, cancelled polled read, local/remote
// provenance, early metadata ordering, non-vacuous production trace.
// ===========================================================================

/// Parses `name=value` pairs from a captured `D01_TRACE` line.
fn trace_fields(line: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        let name_start = index;
        while index < bytes.len() && bytes[index] != b'=' && bytes[index] != b' ' {
            index += 1;
        }
        if index >= bytes.len() || bytes[index] != b'=' {
            index += 1;
            continue;
        }
        let name = line[name_start..index].to_owned();
        index += 1;
        if index < bytes.len() && bytes[index] == b'"' {
            index += 1;
            let value_start = index;
            while index < bytes.len() && bytes[index] != b'"' {
                index += 1;
            }
            out.push((name, line[value_start..index].to_owned()));
            index += 1;
        } else {
            let value_start = index;
            while index < bytes.len() && bytes[index] != b' ' {
                index += 1;
            }
            out.push((name, line[value_start..index].to_owned()));
        }
    }
    out
}

fn trace_field<'a>(fields: &'a [(String, String)], name: &str) -> Option<&'a str> {
    fields
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

fn trace_lines(stderr: &str) -> Vec<&str> {
    stderr
        .lines()
        .filter(|line| line.starts_with("D01_TRACE "))
        .collect()
}

fn header_for(id_byte: u8) -> HeaderInput {
    HeaderInput {
        request_id: vec![id_byte; 16],
        supported_versions: vec![1],
        required_capabilities: vec![1],
        optional_capabilities: vec![2],
        timeout_ms: 2_000,
    }
}

fn probe_header_for(id_byte: u8) -> HeaderInput {
    HeaderInput {
        request_id: vec![id_byte; 16],
        supported_versions: vec![1],
        required_capabilities: vec![2],
        optional_capabilities: vec![],
        timeout_ms: 10_000,
    }
}

// ---------------------------------------------------------------- F1-N01

#[tokio::test]
async fn f1_n01_stalled_flow_control_shutdown_is_bounded_and_typed() {
    let fixture = ChildFixture::create();
    let mut server = ChildServer::spawn(&fixture, ChildLimits::default(), VARIANT_OK).await;
    // Capture the real spawned pid before the server handle is consumed, so the
    // reaped receipt is compared against an independent observation.
    let spawned_pid = server.pid;
    assert_ne!(spawned_pid, 0, "F2-N01 spawned pid must be non-zero");
    assert_ne!(
        spawned_pid,
        std::process::id(),
        "F2-N01 child must not be the parent"
    );
    let pki = fixture.pki();
    let leaf = pki.client("coordinator");
    let config = ClientConfig::new(
        format!("https://127.0.0.1:{}", server.port),
        ClientTlsMaterial::new(leaf.cert_pem(), leaf.key_pem(), pki.ca_a_pem(), "localhost")
            .expect("material"),
    )
    .expect("config")
    .with_lowered_windows(16_384, 32_768)
    .expect("lowered windows");
    let mut client = RpcClient::connect(config).await.expect("connect");

    let mut reader = client
        .probe_transport(
            probe_header_for(0x61),
            ProbeInput {
                sample_count: 128,
                sample_bytes: 8_192,
                interval_ms: 0,
            },
            Duration::from_secs(12),
        )
        .await
        .expect("F1-N01 admitted");
    assert!(matches!(
        reader.next_event().await.expect("start"),
        Some(ProbeEvent::Start { .. })
    ));

    // Establish a real stall barrier: a live producer, partial generation and
    // exactly one buffered sample, stable across two observations.
    let mut previous = None;
    let barrier = wait_for_snapshot(&mut server, Duration::from_millis(500), |snapshot| {
        let enqueued = snapshot.get("samples_enqueued");
        let received = snapshot.get("samples_received");
        let stable = snapshot.get("active_producers") == 1
            && enqueued > 0
            && enqueued < 128
            && enqueued == received + 1
            && previous == Some(enqueued);
        previous = Some(enqueued);
        stable
    })
    .await
    .expect("F1-N01 real transport stall barrier");

    // STOP while the reader is still owned and unpolled.
    let completed_before = barrier.get("completed");
    let receipt = server.stop_with_receipt().await;
    assert_eq!(receipt.pid, spawned_pid, "F2-N01 reaped the spawned child");
    assert!(receipt.stop_seen, "F1-N01 stop must be observed");
    assert!(
        !receipt.stderr_overflow,
        "F1-N01 stderr capture must not overflow"
    );
    assert_eq!(
        receipt.snapshot.get("active_work"),
        0,
        "F1-N01 cooperative application cancellation"
    );
    assert_eq!(receipt.snapshot.get("active_producers"), 0, "F1-N01");
    assert_eq!(
        receipt.snapshot.get("completed"),
        completed_before,
        "F1-N01 no additional clean producer completion"
    );
    assert!(
        receipt.elapsed_ms <= 7_000,
        "F1-N01 bounded cooperative return, got {}ms",
        receipt.elapsed_ms
    );
    match receipt.outcome {
        StopOutcome::Ok => assert!(receipt.exit_success, "F1-N01 clean exit"),
        StopOutcome::DrainTimeout => {
            assert!(
                !receipt.exit_success,
                "F1-N01 a typed drain timeout must not exit cleanly"
            );
        }
        other => panic!("F1-N01 unexpected typed outcome {other:?}"),
    }

    // Resuming must never reveal a validated End.
    let mut saw_end = false;
    let mut terminal = None;
    loop {
        match reader.next_event().await {
            Ok(Some(ProbeEvent::End { .. })) => saw_end = true,
            Ok(Some(_)) => {}
            Ok(None) => break,
            Err(error) => {
                terminal = Some(error);
                break;
            }
        }
    }
    assert!(!saw_end, "F1-N01 no End from an interrupted stream");
    assert!(terminal.is_some(), "F1-N01 one terminal error expected");
    assert!(!reader.is_complete(), "F1-N01 not complete");
    assert!(
        reader.next_event().await.expect("fused").is_none(),
        "F1-N01"
    );
}

// ---------------------------------------------------------------- F1-N02

#[tokio::test]
async fn f1_n02_cancelled_polled_read_is_reported_and_released() {
    let fixture = ChildFixture::create();
    let mut server = ChildServer::spawn(&fixture, ChildLimits::default(), VARIANT_OK).await;
    let pki = fixture.pki();
    let mut client = connect(&server, pki, "coordinator").await.expect("connect");

    let mut reader = client
        .probe_transport(
            HeaderInput {
                timeout_ms: 8_000,
                ..probe_header_for(0x62)
            },
            ProbeInput {
                sample_count: 8,
                sample_bytes: 4,
                interval_ms: 1_000,
            },
            Duration::from_secs(10),
        )
        .await
        .expect("F1-N02 admitted");
    assert!(matches!(
        reader.next_event().await.expect("start"),
        Some(ProbeEvent::Start { .. })
    ));
    assert!(matches!(
        reader.next_event().await.expect("sample1"),
        Some(ProbeEvent::Sample { sequence: 1, .. })
    ));

    // The next sample is spaced one second later, so the read is genuinely
    // pending; poll it once and then drop only that future.
    {
        let mut pending = Box::pin(reader.next_event());
        assert!(
            futures::poll!(pending.as_mut()).is_pending(),
            "F1-N02 read must be pending between samples"
        );
        drop(pending);
    }

    let error = reader.next_event().await.expect_err("F1-N02");
    assert!(
        matches!(error, CallError::Transport(TransportFailure::Closed)),
        "F1-N02 cancelled polled read reports Closed, got {error:?}"
    );
    assert!(!reader.is_complete(), "F1-N02 never complete");
    assert!(
        reader.next_event().await.expect("fused").is_none(),
        "F1-N02"
    );

    // Real server-side cancellation is observable.
    assert!(
        wait_for_snapshot(&mut server, Duration::from_millis(3_000), |snapshot| {
            snapshot.get("active_work") == 0
                && snapshot.get("cancelled_stops") >= 1
                && snapshot.get("completed") == 0
        })
        .await
        .is_some(),
        "F1-N02 producer cancelled and permits released within the bound"
    );

    // The wrapper remains usable after the cancelled read.
    client
        .negotiate(header_for(0x63), Duration::from_secs(4))
        .await
        .expect("F1-N02 valid call after cancellation");
    let stopped = server.stop().await;
    assert_eq!(stopped.get("active_producers"), 0);
}

// ---------------------------------------------------------------- F1-N03

#[tokio::test]
async fn f1_n03_local_validation_is_never_reported_as_remote() {
    let fixture = ChildFixture::create();
    let mut server = ChildServer::spawn(&fixture, ChildLimits::default(), VARIANT_OK).await;
    let pki = fixture.pki();
    let mut client = connect(&server, pki, "coordinator").await.expect("connect");

    let before = server.snapshot().await;

    // Invalid correlation length.
    let mut short = header_for(0x64);
    short.request_id = vec![0x64; 15];
    for (label, header, timeout) in [
        ("short-id", short, Duration::from_secs(2)),
        ("zero-timeout", header_for(0x65), Duration::ZERO),
        (
            "long-timeout",
            header_for(0x66),
            Duration::from_secs(12) + Duration::from_millis(1),
        ),
    ] {
        let error = client
            .negotiate(header, timeout)
            .await
            .expect_err("F1-N03 local rejection");
        assert!(
            error.as_service_error().is_none(),
            "F1-N03 {label} must not claim remote provenance"
        );
        match error {
            CallError::LocalValidation(service) => {
                assert_eq!(service.code(), ErrorCode::InvalidRequest, "F1-N03 {label}");
                assert_eq!(service.to_string(), "invalid request", "F1-N03 {label}");
            }
            other => panic!("F1-N03 {label} expected LocalValidation, got {other:?}"),
        }
    }

    // Invalid probe shape is local too.
    let error = client
        .probe_transport(
            probe_header_for(0x67),
            ProbeInput {
                sample_count: 0,
                sample_bytes: 1,
                interval_ms: 0,
            },
            Duration::from_secs(4),
        )
        .await
        .expect_err("F1-N03 invalid shape");
    assert!(
        matches!(error, CallError::LocalValidation(_)),
        "F1-N03 shape"
    );

    let after_local = server.snapshot().await;
    assert_eq!(
        after_local.get("negotiate"),
        before.get("negotiate"),
        "F1-N03 no dispatch for local rejections"
    );
    assert_eq!(after_local.get("probe"), before.get("probe"), "F1-N03");

    // Structurally valid but semantically unsupported requests are remote.
    let error = client
        .negotiate(
            HeaderInput {
                required_capabilities: vec![99],
                ..header_for(0x68)
            },
            Duration::from_secs(4),
        )
        .await
        .expect_err("F1-N03 unsupported capability");
    match error {
        CallError::Remote(service) => {
            assert_eq!(
                service.code(),
                ErrorCode::UnsupportedRequiredCapability,
                "F1-N03"
            );
            assert_eq!(
                service.request_id(),
                Some(RequestId::new(&[0x68; 16]).expect("id")),
                "F1-N03 verified correlation"
            );
        }
        other => panic!("F1-N03 expected verified Remote, got {other:?}"),
    }

    // Probe without capability 2 explicitly required: server-typed rejection.
    let error = client
        .probe_transport(
            HeaderInput {
                required_capabilities: vec![1],
                optional_capabilities: vec![2],
                ..probe_header_for(0x69)
            },
            ProbeInput {
                sample_count: 1,
                sample_bytes: 1,
                interval_ms: 0,
            },
            Duration::from_secs(4),
        )
        .await
        .expect_err("F1-N03 missing required cap2");
    assert!(
        matches!(error, CallError::Remote(ref service) if service.code() == ErrorCode::UnsupportedRequiredCapability),
        "F1-N03 got {error:?}"
    );

    let after_remote = server.snapshot().await;
    assert_eq!(
        after_remote.get("negotiate"),
        before.get("negotiate"),
        "F1-N03 verified remote rejections do not dispatch"
    );
    assert_eq!(after_remote.get("probe"), before.get("probe"), "F1-N03");

    // One valid negotiation yields exactly one new dispatch.
    client
        .negotiate(header_for(0x6a), Duration::from_secs(4))
        .await
        .expect("F1-N03 valid");
    let summoned = server.snapshot().await;
    assert_eq!(
        summoned.get("negotiate"),
        before.get("negotiate") + 1,
        "F1-N03 exactly one new dispatch"
    );
    let _ = server.stop().await;
}

// ---------------------------------------------------------------- F1-N04

#[tokio::test]
async fn f1_n04_authentication_precedes_application_metadata_extraction() {
    let fixture = ChildFixture::create();
    let mut server = ChildServer::spawn(&fixture, ChildLimits::default(), VARIANT_OK).await;
    let pki = fixture.pki();

    // A forbidden actor with malformed `grpc-timeout` metadata must still be
    // rejected by authentication/authorization, proving the ordering.
    let mut forbidden = raw_client(&server, pki, "search-node").await;
    let mut request = tonic::Request::new(wire::NegotiateRequest {
        header: Some(raw_header(0x6b)),
    });
    request
        .metadata_mut()
        .append("grpc-timeout", "not-a-timeout".parse().expect("ascii"));
    request
        .metadata_mut()
        .append("grpc-timeout", "1S".parse().expect("ascii"));
    let status = forbidden.negotiate(request).await.expect_err("F1-N04");
    assert_eq!(
        domain_code(&status),
        Some(ErrorCode::Forbidden.as_u32()),
        "F1-N04 auth precedes metadata parsing"
    );

    // An authorized actor with the same malformed metadata either fails in the
    // framework (no typed detail) or reaches the application validator.
    let mut allowed = raw_client(&server, pki, "coordinator").await;
    let mut request = tonic::Request::new(wire::NegotiateRequest {
        header: Some(raw_header(0x6c)),
    });
    request
        .metadata_mut()
        .append("grpc-timeout", "not-a-timeout".parse().expect("ascii"));
    request
        .metadata_mut()
        .append("grpc-timeout", "1S".parse().expect("ascii"));
    match allowed.negotiate(request).await {
        Ok(_) => panic!("F1-N04 malformed metadata must not succeed"),
        Err(status) => {
            if let Some(code) = domain_code(&status) {
                assert_eq!(
                    code,
                    ErrorCode::InvalidRequest.as_u32(),
                    "F1-N04 app-visible malformed timeout is a typed invalid request"
                );
            }
            // A pre-handler framework rejection without a typed detail is also
            // acceptable and must never dispatch.
        }
    }

    let snapshot = server.snapshot().await;
    assert_eq!(snapshot.get("negotiate"), 0, "F1-N04 no dispatch");
    let _ = server.stop().await;
}

// ---------------------------------------------------------------- F1-N05

#[tokio::test]
async fn f1_n05_production_trace_events_are_exact_and_secret_free() {
    let fixture = ChildFixture::create();
    let mut server = ChildServer::spawn(&fixture, ChildLimits::default(), VARIANT_OK).await;
    let pki = fixture.pki();
    let leaf = pki.client("coordinator");

    // L01: admitted unary event with spoofed metadata in the request.
    let mut raw = raw_client(&server, pki, "coordinator").await;
    let mut request = tonic::Request::new(wire::NegotiateRequest {
        header: Some(raw_header(0x71)),
    });
    request
        .metadata_mut()
        .insert("principal", rpc::pki::SECRET_MARKER.parse().expect("ascii"));
    request.metadata_mut().insert(
        "x-quervant-role",
        rpc::pki::SECRET_MARKER.parse().expect("ascii"),
    );
    raw.negotiate(request).await.expect("F1-L01 negotiate");

    // L02: a complete successful probe transcript.
    let mut client = connect(&server, pki, "coordinator").await.expect("connect");
    let mut reader = client
        .probe_transport(
            probe_header_for(0x72),
            ProbeInput {
                sample_count: 2,
                sample_bytes: 3,
                interval_ms: 0,
            },
            Duration::from_secs(6),
        )
        .await
        .expect("F1-L02 admitted");
    while let Some(event) = reader.next_event().await.expect("event") {
        if matches!(event, ProbeEvent::End { .. }) {
            break;
        }
    }
    assert!(reader.is_complete(), "F2-L01 completed transcript");

    // F2-L01: a *positive* partial stream. Without a real emitted sample the
    // accounting defect is invisible, so read and assert the first sample.
    let before_partial = wait_for_snapshot(&mut server, Duration::from_millis(3_000), |snapshot| {
        snapshot.get("active_work") == 0 && snapshot.get("active_producers") == 0
    })
    .await
    .expect("F2-L01 quiescent before the partial probe");
    assert_eq!(
        before_partial.get("samples_received"),
        2,
        "F2-L01 exactly two samples received before the partial probe"
    );
    let completed_before = before_partial.get("completed");
    let cancelled_before = before_partial.get("cancelled_stops");

    let mut interrupted = client
        .probe_transport(
            probe_header_for(0x73),
            ProbeInput {
                sample_count: 64,
                sample_bytes: 2,
                interval_ms: 1_000,
            },
            Duration::from_secs(10),
        )
        .await
        .expect("F1-L03 admitted");
    assert!(matches!(
        interrupted.next_event().await.expect("start"),
        Some(ProbeEvent::Start { .. })
    ));
    match interrupted.next_event().await.expect("sample 1") {
        Some(ProbeEvent::Sample { sequence, data }) => {
            assert_eq!(sequence, 1, "F2-L01 first partial sample sequence");
            assert_eq!(data, vec![1u8, 1], "F2-L01 first partial sample bytes");
        }
        other => panic!("F2-L01 expected a real first sample, got {other:?}"),
    }

    // The producer must still be live at this point, so an interrupted stream is
    // genuinely being measured rather than already finished.
    let live = server.snapshot().await;
    assert!(
        live.get("samples_received") > before_partial.get("samples_received"),
        "F2-L01 domain receiver observed the partial sample"
    );
    assert_eq!(
        live.get("completed"),
        completed_before,
        "F2-L01 no natural completion before interruption"
    );

    drop(interrupted);
    let cancelled = wait_for_snapshot(&mut server, Duration::from_millis(3_000), |snapshot| {
        snapshot.get("active_work") == 0
            && snapshot.get("active_producers") == 0
            && snapshot.get("cancelled_stops") > cancelled_before
            && snapshot.get("completed") == completed_before
    })
    .await
    .expect("F2-L01 explicit cancellation observed");
    assert_eq!(
        cancelled.get("active_work"),
        0,
        "F2-L01 no active work after cancellation"
    );
    assert_eq!(
        cancelled.get("active_producers"),
        0,
        "F2-L01 no active producer after cancellation"
    );

    let receipt = server.stop_with_receipt().await;
    assert!(receipt.stop_seen, "F1-N05 stop observed");
    assert!(
        !receipt.stderr_overflow,
        "F1-N05 stderr must not be truncated"
    );
    // F2-L01: independent quiescent-receiver delta for the interrupted probe.
    for key in [
        "samples_received",
        "completed",
        "cancelled_stops",
        "active_work",
        "active_producers",
    ] {
        receipt.snapshot.require(key);
    }
    let partial_received = receipt
        .snapshot
        .get("samples_received")
        .checked_sub(before_partial.get("samples_received"))
        .expect("F2-L01 monotonic samples_received");
    assert!(
        (1..64).contains(&partial_received),
        "F2-L01 partial received delta in range, got {partial_received}"
    );
    assert_eq!(
        receipt.snapshot.get("completed"),
        completed_before,
        "F2-L01 no clean completion of the interrupted probe"
    );
    assert_eq!(
        receipt.snapshot.get("active_work"),
        0,
        "F2-L01 no leaked work"
    );
    assert_eq!(
        receipt.snapshot.get("active_producers"),
        0,
        "F2-L01 no leaked producer"
    );
    let stderr = receipt.stderr.clone();
    assert!(
        !stderr.contains(rpc::trace_capture::OVERFLOW_MARKER),
        "F1-N05 trace collector must not overflow"
    );
    let lines = trace_lines(&stderr);
    assert!(!lines.is_empty(), "F1-L01..L04 production events captured");

    let fields_of = |line: &str| trace_fields(line);

    // L01: exactly one admitted unary event for 0x71.
    let unary: Vec<_> = lines
        .iter()
        .filter(|line| {
            let fields = fields_of(line);
            trace_field(&fields, "request_id") == Some(&"71".repeat(16))
        })
        .collect();
    assert_eq!(unary.len(), 1, "F1-L01 exactly one admitted unary event");
    let fields = fields_of(unary[0]);
    assert_eq!(trace_field(&fields, "method"), Some("Negotiate"), "F1-L01");
    assert_eq!(
        trace_field(&fields, "role"),
        Some("1"),
        "F1-L01 coordinator"
    );
    assert_eq!(trace_field(&fields, "outcome"), Some("ok"), "F1-L01");
    assert_eq!(
        trace_field(&fields, "message"),
        Some("internal control call"),
        "F1-L01"
    );

    // L02: exactly two events for 0x72, with exact aggregates.
    let probe: Vec<_> = lines
        .iter()
        .filter(|line| {
            let fields = fields_of(line);
            trace_field(&fields, "request_id") == Some(&"72".repeat(16))
        })
        .collect();
    assert_eq!(probe.len(), 2, "F1-L02 admission + terminal, no per-sample");
    let admission = fields_of(probe[0]);
    assert_eq!(
        trace_field(&admission, "outcome"),
        Some("streaming"),
        "F1-L02"
    );
    assert_eq!(trace_field(&admission, "role"), Some("1"), "F1-L02");
    let terminal = fields_of(probe[1]);
    assert_eq!(
        trace_field(&terminal, "message"),
        Some("probe stream terminated"),
        "F1-L02"
    );
    assert_eq!(trace_field(&terminal, "outcome"), Some("eof"), "F1-L02");
    assert_eq!(
        trace_field(&terminal, "method"),
        Some("ProbeTransport"),
        "F1-L02 terminal method"
    );
    assert_eq!(
        trace_field(&terminal, "role"),
        Some("1"),
        "F1-L02 terminal verified role"
    );
    assert_eq!(trace_field(&terminal, "samples"), Some("2"), "F1-L02");
    assert_eq!(trace_field(&terminal, "payload_bytes"), Some("6"), "F1-L02");

    // F2-L01: the interrupted probe must expose accurate non-zero partial
    // aggregates, the verified role and the real terminal outcome.
    let interrupted_lines: Vec<_> = lines
        .iter()
        .filter(|line| {
            let fields = fields_of(line);
            trace_field(&fields, "request_id") == Some(&"73".repeat(16))
        })
        .collect();
    assert_eq!(
        interrupted_lines.len(),
        2,
        "F2-L01 exactly one admission and one terminal event"
    );
    let partial_admission = fields_of(interrupted_lines[0]);
    assert_eq!(
        trace_field(&partial_admission, "message"),
        Some("internal control call"),
        "F2-L01 partial admission event"
    );
    assert_eq!(
        trace_field(&partial_admission, "method"),
        Some("ProbeTransport"),
        "F2-L01 partial admission method"
    );
    assert_eq!(
        trace_field(&partial_admission, "role"),
        Some("1"),
        "F2-L01 partial admission role"
    );
    assert_eq!(
        trace_field(&partial_admission, "outcome"),
        Some("streaming"),
        "F2-L01 partial admission outcome"
    );

    let terminal_fields = fields_of(interrupted_lines[1]);
    assert_eq!(
        trace_field(&terminal_fields, "message"),
        Some("probe stream terminated"),
        "F2-L01 partial terminal event"
    );
    assert_eq!(
        trace_field(&terminal_fields, "method"),
        Some("ProbeTransport"),
        "F2-L01 partial terminal method"
    );
    assert_eq!(
        trace_field(&terminal_fields, "role"),
        Some("1"),
        "F2-L01 terminal verified role"
    );
    let outcome = trace_field(&terminal_fields, "outcome").expect("F2-L01 terminal outcome");
    assert_ne!(outcome, "eof", "F2-L01 no clean EOF on interruption");
    assert!(
        matches!(outcome, "dropped" | "error"),
        "F2-L01 interrupted outcome, got {outcome:?}"
    );

    let traced_samples: u64 = trace_field(&terminal_fields, "samples")
        .expect("F2-L01 terminal samples field")
        .parse::<u64>()
        .expect("F2-L01 samples parses");
    let traced_payload: u64 = trace_field(&terminal_fields, "payload_bytes")
        .expect("F2-L01 terminal payload_bytes field")
        .parse::<u64>()
        .expect("F2-L01 payload_bytes parses");
    assert!(
        (1..64).contains(&traced_samples),
        "F2-L01 partial sample count non-zero and below the requested count, got {traced_samples}"
    );
    assert_eq!(
        traced_samples, partial_received,
        "F2-L01 trace samples equal the independent receiver delta"
    );
    assert_eq!(
        traced_payload,
        traced_samples.checked_mul(2).expect("F2-L01 payload math"),
        "F2-L01 partial payload equals 2 bytes per sample"
    );
    assert!(
        (2..128).contains(&traced_payload),
        "F2-L01 partial payload bounded and non-zero, got {traced_payload}"
    );

    // L04/F2-L01: only the prescribed field names appear, each exactly once.
    let allowed_admission = [
        "target",
        "message",
        "method",
        "role",
        "outcome",
        "request_id",
    ];
    let allowed_terminal = [
        "target",
        "message",
        "method",
        "role",
        "outcome",
        "request_id",
        "samples",
        "payload_bytes",
    ];
    let sorted_names = |fields: &[(String, String)]| {
        let mut names: Vec<String> = fields.iter().map(|(name, _)| name.clone()).collect();
        names.sort();
        names
    };
    for line in &lines {
        let fields = fields_of(line);
        let is_terminal = trace_field(&fields, "message") == Some("probe stream terminated");
        let allowed: &[&str] = if is_terminal {
            &allowed_terminal
        } else {
            &allowed_admission
        };
        for (name, _) in &fields {
            assert!(
                allowed.contains(&name.as_str()),
                "F1-L04 unexpected trace field {name:?}"
            );
        }
        let mut expected: Vec<String> = allowed.iter().map(|name| (*name).to_owned()).collect();
        expected.sort();
        assert_eq!(
            sorted_names(&fields),
            expected,
            "F2-L01 exact field multiset for each captured event"
        );
    }

    // F2-L02/L04: actual certificate *and private-key* bodies must be absent,
    // including contiguous concatenations (leakage without armor/newlines).
    f2_assert_pem_body_absent(&stderr, &leaf.cert_pem(), "client certificate");
    f2_assert_pem_body_absent(&stderr, &leaf.key_pem(), "client private key");
    f2_assert_pem_body_absent(&stderr, &pki.server.cert_pem(), "server certificate");
    f2_assert_pem_body_absent(&stderr, &pki.server.key_pem(), "server private key");

    let forbidden = [
        rpc::pki::SECRET_MARKER.to_owned(),
        "PRIVATE KEY".to_owned(),
        "BEGIN CERTIFICATE".to_owned(),
        rpc::pki::hex(&pki.client("coordinator").fingerprint),
        rpc::pki::hex(&pki.server.fingerprint),
        "coordinator".to_owned(),
    ];
    for needle in &forbidden {
        assert!(
            !stderr.contains(needle.as_str()),
            "F1-L04 captured output must not contain a secret or principal"
        );
    }
    assert_eq!(
        receipt.outcome,
        StopOutcome::Ok,
        "F1-N05 clean shutdown expected"
    );
}

/// Asserts that no substantive body line of `pem`, nor its concatenation, appears
/// in the captured output. Reports only the fixture kind, never the material.
fn f2_assert_pem_body_absent(stderr: &str, pem: &[u8], kind: &'static str) {
    let text = std::str::from_utf8(pem).expect("fixture PEM must be UTF-8");
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("-----"))
        .collect();
    assert!(!lines.is_empty(), "F2-L02 missing {kind} fixture body");
    assert!(
        lines.iter().any(|line| line.len() >= 32),
        "F2-L02 missing substantive {kind} fixture body"
    );
    for line in lines.iter().copied().filter(|line| line.len() >= 32) {
        assert!(
            !stderr.contains(line),
            "F2-L02 {kind} fixture material leaked into capture"
        );
    }
    let joined = lines.concat();
    assert!(
        !joined.is_empty() && !stderr.contains(&joined),
        "F2-L02 contiguous {kind} fixture material leaked into capture"
    );
}
