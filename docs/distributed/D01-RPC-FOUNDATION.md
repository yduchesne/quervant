# D01 — Internal service contracts and secure RPC foundation

**Status:** IMPLEMENTED — internal transport foundation only. Not a public API, not
cluster readiness and not query execution.
**Crate:** `quervant-distributed` (`service` + `rpc` modules).
**Normative parents:** [DS-001](09-SERVICE-PROTOCOLS.md), [W0 contract review](W0-CONTRACT-REVIEW.md),
[ROADMAP](ROADMAP.md), [AGENTS.md](../../AGENTS.md), [INTEGRATION_ROADMAP](../INTEGRATION_ROADMAP.md).

## 1. What D01 provides

1. Transport-neutral domain contracts: typed request context, stable error codes,
   version/capability negotiation, bounded finite pull-facing result stream,
   cancellation and limit ownership.
2. One internal, versioned Protobuf package with exactly two methods, and a real
   Tonic/Prost HTTP/2 **mutual-TLS** server and client that carry them.
3. Authenticated caller roles derived only from a verified TLS leaf certificate
   fingerprint bound to static operator configuration, with fail-closed
   method/role policy evaluated before dispatch.
4. Bounds on decoded/encoded messages, application work, accepted connections,
   concurrent streams, diagnostic output, timers and shutdown.
5. Deterministic unit/adversarial tests plus a real two-OS-process TCP+mTLS
   acceptance suite with runtime-generated PKI.

D01 deliberately does **not** provide: query execution, shard fan-out, result
streaming for queries, catalog/topology, placement, elections, writer grants,
ObjectStore/RustFS changes, public HTTP/gRPC, service discovery, deployment
packaging or certificate issuance/rotation.

## 2. Wire contract (frozen for v1)

- Package: `quervant.internal.control.v1`
- Service: `InternalNodeControl`
- Methods (full paths):
  - `/quervant.internal.control.v1.InternalNodeControl/Negotiate` (unary)
  - `/quervant.internal.control.v1.InternalNodeControl/ProbeTransport` (server stream)
- Protocol version value: `1` (independent of package naming)
- Capability IDs: `1 = CAP_NEGOTIATION_V1`, `2 = CAP_TRANSPORT_PROBE_V1`; the server
  advertises exactly `[1, 2]` and allocates no later IDs.
- Schema: [`proto/internal/v1/control.proto`](../../crates/quervant-distributed/proto/internal/v1/control.proto)

`ProbeTransport` requires capability `2` in the request's **required** list; a
successful reply is only accepted when that capability is also advertised *and*
enabled. `Negotiate` needs no capability at all.

`ProbeTransport` is a **transport diagnostic**. It proves bounded streaming, deadline,
cancellation, backpressure and terminal-status mechanics across a real socket. Its
frames are not query results, shard data, cursors or progress for any search. A real
bounded shard-result producer belongs to D07/D12.

There is no `ExecuteShardPlan`, no `StreamShardResults`, no reflection service and no
health service. An unknown RPC path yields the framework's `UNIMPLEMENTED` status and
never a fabricated typed success.

## 3. Negotiation rules

Every call negotiates independently; there is no session, cached grant or implicit
downgrade.

- Supported versions `{1}`; a call selects `1` iff it offers `1`, else
  `IncompatibleProtocol`.
- `supported_versions` must hold 1–8 entries; each capability list holds 0–16
  entries with at most 16 combined. Every ID must be non-zero, lists must be
  duplicate-free, and required/optional must not overlap.
- Unknown **required** capability → `UnsupportedRequiredCapability`.
  Unknown **optional** capability is ignored.
- `enabled = sorted((required ∪ optional) ∩ supported)`; the supported list is
  exactly `[1, 2]`.
- `ProbeTransport` must list capability `2` in its **required** list.
- The body work budget must be 1..=`max_timeout_ms` (hard maximum 10 000 ms). A
  `grpc-timeout` value, when present, is parsed strictly (`1..=8` ASCII digits plus
  one of `H M S m u n`); the effective budget is the minimum of body and header.
  A zero header duration is a typed deadline failure, not an unlimited call.

## 4. Identity, roles and trust

- Identity is the SHA-256 fingerprint of the **first leaf** certificate of the
  verified TLS session, matched exactly against immutable operator bindings.
- The certificate chain, subject/CN, chain issuer, request metadata and request body
  never contribute identity, role or authority.
- TLS is verified by the TLS library: configured CA, validity window, usages and the
  explicitly configured expected server DNS name (no native roots, no
  trust-on-first-use, no plaintext fallback).
- Bindings: 1–64 entries; principal ID 1–64 characters of `[A-Za-z0-9_.-]`; unique
  non-zero fingerprint and unique principal ID.

D01 endpoint role designation: `SearchNode` (`4`), reported in `NegotiationReply`.
This is the transport endpoint's role, not cluster readiness.

| Authenticated role | `Negotiate` | `ProbeTransport` |
|---|---|---|
| `Coordinator` | allow | allow |
| `QueryAggregator` | allow | allow |
| `IndexingCoordinator` | allow | allow |
| `SearchNode` | deny | deny |
| `PublicationAuthority` | deny | deny |
| missing / unenrolled | reject authentication | reject authentication |

Rejection order: TLS and bounded decode → verified-leaf authentication → method/role
policy → envelope structure → version → required capabilities → method-required
capability → deadline/shutdown → non-blocking work admission → dispatch.

## 5. Typed errors and status mapping

| Code | Variant | gRPC status |
|---:|---|---|
| 1 | `InvalidRequest` | `InvalidArgument` |
| 2 | `Unauthenticated` | `Unauthenticated` |
| 3 | `Forbidden` | `PermissionDenied` |
| 4 | `IncompatibleProtocol` | `FailedPrecondition` |
| 5 | `UnsupportedRequiredCapability` | `FailedPrecondition` |
| 6 | `ResourceExhausted` | `ResourceExhausted` |
| 7 | `DeadlineExceeded` | `DeadlineExceeded` |
| 8 | `Cancelled` | `Cancelled` |
| 9 | `Unavailable` | `Unavailable` |
| 10 | `Internal` | `Internal` |
| 11 | `UnsupportedOperation` | `Unimplemented` |
| 12 | `IncompleteStream` | `DataLoss` (client-local transcript failure) |

Errors carry a fixed short ASCII message and, once validated, the correlation ID.
They never carry caller text, certificate data, principal identifiers or peer
messages. The status detail is a private ≤64-byte `ErrorDetail` protobuf, **not** a
`google.rpc.Status` envelope. A status without a decodable, consistent, known detail
is treated as a transport failure — never promoted to a typed application error.

## 6. Limits

| Limit | Default | Accepted range |
|---|---:|---|
| Encoded message bytes (each direction) | 16 384 | fixed |
| Application work budget | 10 000 ms | 1..=10 000 |
| Diagnostic samples | 128 | 1..=128 |
| Bytes per sample | 8 192 | 1..=8 192 |
| Inter-sample interval | 1 000 ms max | 0..=1 000 |
| Total diagnostic payload | 1 048 576 B | 1..=1 048 576 |
| Counted TCP connections | 16 | 1..=64 |
| Concurrent HTTP/2 streams per connection | 8 | fixed |
| Global active application work | 16 | 1..=64 |
| Per-principal active work | 4 | 1..=global |
| Application queue per stream | 1 frame | fixed |
| TLS handshake / client connect | 3 s | fixed |
| HTTP/2 windows (stream / connection) | 65 536 / 262 144 B | client may lower only |
| Connection max age / grace | 60 s / 2 s | fixed |
| Keepalive interval / timeout | 20 s / 5 s | fixed |
| Shutdown drain wait | 5 s | fixed |

Admission is non-blocking: one global semaphore and one semaphore per bound principal,
both taken with `try_acquire_owned`. Overload → `ResourceExhausted` with no waiter
queue. A context owns both permits and releases them on every path.

## 7. Diagnostic event contract

`ProbeTransport` requires exactly this transcript and nothing else:

1. `Start` — sequence `0`, the verified negotiation transcript and the exact shape.
2. Samples — sequences `1..=N` in order, each exactly `sample_bytes` long, each byte
   equal to `sequence % 251`.
3. `End` — sequence `N+1`, `emitted_samples == N`, `payload_bytes == N * sample_bytes`.
4. Clean EOF.

The producer reserves a channel slot **before** building a frame, so a stalled
consumer cannot materialize a transcript. On deadline, cancellation, receiver close
or shutdown the producer stops without enqueuing a success `End`, releases its permits
and records a typed terminal outcome. The client yields `End` only after it has also
observed a clean EOF; a truncated or over-long stream is `IncompleteStream`.

## 8. Embedding

The library never installs a global tracing subscriber and never creates a Tokio
runtime; the embedding process owns both.

```rust,ignore
use quervant_distributed::rpc::{
    ClientConfig, ClientTlsMaterial, ProbeReader, RpcClient, RpcServer, ServerConfig,
    ServerTlsMaterial,
};
use quervant_distributed::service::{HeaderInput, PeerBinding, ProbeInput, RpcLimits, ServiceRole};

// Server: validated configuration, then a caller-bound listener.
let tls = ServerTlsMaterial::new(server_chain_pem, server_key_pem, client_ca_pem)?;
let binding = PeerBinding::new(leaf_fingerprint, "aggregator-1", ServiceRole::QueryAggregator)?;
let server = RpcServer::new(ServerConfig::new(tls, vec![binding], RpcLimits::default())?)?;
let stats = server.stats_handle();
let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
let shutdown = tokio_util::sync::CancellationToken::new();
tokio::spawn(async move { server.serve(listener, shutdown).await });

// Client: explicit endpoint, identity, trust root and expected DNS name.
let tls = ClientTlsMaterial::new(client_chain_pem, client_key_pem, server_ca_pem, "localhost")?;
let mut client = RpcClient::connect(ClientConfig::new("https://127.0.0.1:50051", tls)?).await?;

let negotiate_header = HeaderInput {
    request_id: vec![0x11; 16],
    supported_versions: vec![1],
    required_capabilities: vec![1],
    optional_capabilities: vec![2],
    timeout_ms: 2_000,
};
let negotiation = client
    .negotiate(negotiate_header, std::time::Duration::from_secs(4))
    .await?;
assert_eq!(negotiation.selected_version(), 1);

// `ProbeTransport` must carry capability 2 in the **required** list; offering it
// only as optional is rejected. The correlation id is independent per call.
let probe_header = HeaderInput {
    request_id: vec![0x12; 16],
    supported_versions: vec![1],
    required_capabilities: vec![2],
    optional_capabilities: vec![],
    timeout_ms: 5_000,
};
let mut reader: ProbeReader = client
    .probe_transport(
        probe_header,
        ProbeInput { sample_count: 3, sample_bytes: 16, interval_ms: 0 },
        std::time::Duration::from_secs(6),
    )
    .await?;
while let Some(event) = reader.next_event().await? {
    // Start, Samples, then a validated End.
    let _ = event;
}
```

The same signatures are compile-checked by the public contract test
`server_and_client_are_constructible_from_valid_material` in
[`tests/rpc_contract.rs`](../../crates/quervant-distributed/tests/rpc_contract.rs).

## 9. Known limitations and deferred owners

| Topic | D01 proves | Not proven / owner |
|---|---|---|
| TLS trust | Configured CA, hostname, client chain and enrolled leaf role; rejects wrong/missing/expired certs; no plaintext | PKI issuance, rotation, revocation, membership; index/tenant/shard authorization — D02/D04/D13 |
| Transport | Bounded diagnostic data, negotiation, typed errors, real TCP+mTLS, deadline/cancellation/cleanup, connection/work/queue caps | Total process RSS, sustained load/DoS sizing, rollout — D13/D15 |
| Streaming | Finite diagnostic terminal/error contract and a demand-facing bounded producer | Real shard query producer, attempt identity, global merge, resumability — D07/D10/D12 |
| Compatibility | v1 wire IDs, unknown-required rejection, literal wire fixtures | Mixed released binaries and rolling upgrades — D13/D15 |
| Storage / cluster | Nothing (unchanged) | Catalog/etcd D02, publication authority D04, recovery D05. W0 IG-01–04 remain open. |

## 10. Tests

- Unit/adversarial: inline `#[cfg(test)]` modules under `src/service/` and `src/rpc/`.
- Public contract and wire fixtures: `tests/rpc_contract.rs`.
- Real two-process TCP+mTLS acceptance: `tests/rpc_process.rs` with support in
  `tests/rpc/{pki,fixtures,process}.rs`.
- Test map: [D01 test traceability](../pr-artifacts/d01-service-rpc/test-traceability.md).

## 11. F1 corrections (strict lifecycle, client validation and trace proof)

This section records the reviewed F1 behaviour. It refines §§4–9 above; no wire,
limit, role, dependency or producer contract changed.

### 11.1 Prepared TLS boundary (before any listener)

`ServerTlsMaterial::new` performs **structural** checks only (non-empty, bounded,
expected PEM armor label). It is not an accepted TLS configuration and not a
handshake. `RpcServer::new` is the definitive prepared boundary: it builds the real
Tonic/rustls acceptor, which parses the certificate chain, key and trust root and
rejects a certificate/key mismatch. Malformed operator material therefore yields
`StartupError::Tls` **before** the embedding caller binds a listener. Actual peer
chain, validity window, EKU/SAN, mutual authentication and enrollment remain the
TLS library's and role table's job at handshake time.

### 11.2 One absolute caller deadline

`tokio::time::timeout_at` polls the inner future *first*, so a ready value can win
at or past expiry. The client therefore uses one strict helper for connect, unary,
stream open, every stream read and the final EOF: it checks the deadline before
polling, after polling, and immediately before publishing success. At exact
equality the deadline wins even when data, `End` or EOF is already buffered. There
is one absolute deadline per call; it is never refreshed per frame, and the server
body budget remains an independent server-side bound.

### 11.3 Reader states, interruption and `is_complete`

States are `NeedStart`, `Samples`, `NeedEnd`, `Complete`, `Failed`. A validated
`End` is yielded only after a **separate** clean EOF observation inside the same
deadline. Dropping a polled `next_event` future cancels the underlying source; the
retained reader then reports exactly one interruption (`TransportFailure::Closed`)
rather than a clean end. After `Complete` or `Failed` the reader is fused and
returns `Ok(None)`; `is_complete()` is true only for `Complete`, so an interrupted
stream can never look like a successful one.

### 11.4 Local versus verified-remote errors

`CallError` now distinguishes provenance explicitly:

| Variant | Meaning |
|---|---|
| `LocalValidation(ServiceError)` | rejected by this client before any request was sent (syntax, shape, budget) |
| `Remote(ServiceError)` | a *verified* remote error: bounded, decodable, known, status-consistent detail |
| `Transport(TransportFailure)` | transport status/connect/deadline/closed failure |
| `ProtocolViolation(ProtocolViolation)` | the peer's reply or transcript violated the protocol |

`as_service_error()` returns `Some` only for `Remote`. `domain_code()` is a
reporting classification and never proves remote authenticity.

Correlation rules for a received status detail: an empty detail blob is a transport
status; an oversize/malformed/unknown/mismatched detail or a foreign/short/zero
correlation id is a protocol violation; code `12` (`IncompleteStream`) is
client-local and is never accepted from a peer; codes `1` (before Start only) and
`2`/`3` (before Start only) may arrive without correlation because they precede
envelope validation; every post-envelope code must carry the exact validated id.

### 11.5 Bounded whole-shutdown

Transport and tracked-producer drains share **one** five-second budget measured
from the moment shutdown (or an unexpected transport exit) is observed. Service
admission/registration is closed first under its existing synchronous lock, and
only then is the internal transport token cancelled — the caller's token is never
handed to Tonic, so the ordering is unambiguous. `Ok` requires: checked close
succeeded, the transport ended successfully (or drained after a requested
shutdown), and the tracker was observed idle before the deadline.

Failures are typed: `DrainTimeout` (budget expired), `Lifecycle` (checked
close/tracker wait could not be proven, including a poisoned lifecycle lock), and
`Transport` (transport error or unexpected exit). A timeout does **not** claim that
Tonic's internal connection tasks have ended; the caller must tear down the owning
runtime/process. A best-effort RAII guard closes admission and cancels the internal
token if the serving future is dropped, but it makes no drain claim.

### 11.6 Production trace contract

Two fixed debug events exist on target `quervant_distributed::rpc::server`:

| Event | Fields |
|---|---|
| `internal control call` | `message`, `method`, `role` (numeric caller role), `outcome`, `request_id` (validated 32 hex) |
| `probe stream terminated` | `message`, `method`, `role`, `outcome` (`eof`/`error`/`dropped`/`frame_too_large`), `request_id`, `samples`, `payload_bytes` |

There is exactly one admission event and at most one terminal event per streaming
response, and no per-frame event. `samples` and `payload_bytes` measure the diagnostic
**Sample frames actually returned by the server's frame adapter**, using each frame's
real data length. They are not client acknowledgements, not protobuf/TLS byte counts,
and not producer or receiver counters. Samples are counted only after a frame passes
its encoded-length check, and the byte total is never derived from an `End` that may
not arrive; therefore an interrupted stream reports a partial, non-zero prefix
(`samples` below the requested count, `payload_bytes == samples * sample_bytes`) while
a clean stream reports the exact requested totals. These counters are diagnostics, not
an authoritative accounting ledger. No PEM, private key, DER, fingerprint, principal identifier, raw peer
status text, caller metadata or payload bytes are logged. The library installs no
subscriber; the acceptance test installs a bounded collector only inside its
separate child process.

### 11.7 Test topology for these contracts

- Deterministic client oracles: `src/rpc/client.rs` `f1_c*`, `f1_e*`, `f1_v*` drive
  the **production** reader core through a bounded scripted stream, with literal
  DTO fixtures authored independently of the encoder.
- Lifecycle/shutdown oracles: `src/rpc/server.rs` `f1_s*` (paused time, injected
  futures at the real shared drain boundary) and `src/service/mod.rs` poison/
  registration cases.
- TLS preparation: `tests/rpc_contract.rs` `f1_t*` with runtime-generated PKI.
- Real boundaries: `tests/rpc_process.rs` `f1_n01`–`f1_n05` (stalled flow-control
  shutdown, cancelled polled read, local/remote provenance, early metadata ordering,
  and non-vacuous production trace capture) alongside the original `n01`–`n19`.
