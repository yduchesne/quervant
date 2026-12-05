# D01-F1 preflight — baseline admission and library-source proof

**Disposition at admission:** ADMITTED. No hard stop triggered.

## Identities (verified against the live remote at P0)

| Item | Value |
|---|---|
| Repository | `yduchesne/quervant` |
| Existing PR | [#148](https://github.com/yduchesne/quervant/pull/148) |
| Branch | `dev/distributed-d01-service-rpc` |
| Live PR state | **OPEN**, `isDraft=false`, `mergeCommit=null` (preserved unchanged) |
| `BASE` | `42cee207737f6c6f3680e90615fbda71bfaa93a3` (`origin/main`; tree `aa2107bd774aa759e93a70001688db797722a5d5`) |
| `START` | `26b65672166f6602e82f08ec4823db00d3d71271` (tree `f231cfcb850fcbedb7cdd1ac8ebda13f989ca5dc`) — equals `origin/dev/distributed-d01-service-rpc` |
| `BASE` ancestor of `START` | yes (`git merge-base --is-ancestor`) |
| Working tree at P0 | clean (only the pre-existing untracked `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt` in the primary checkout, untouched) |
| Historical D01 qualified source | `9ede2e807747e2adff43db73d1800330ea3f19f3` |
| `9ede2e80..26b65672` diff | 11 **added** Markdown files under `docs/pr-artifacts/d01-service-rpc/` only; no executable input |
| Plan copy SHA-256 (original == copy) | `a8fb2dee82120af3027355568f77a999dbc073bb7b80e44ecdadae81052a1325` |

Toolchain/tools (P0): `rustc 1.98.1 (48a229cea 2026-09-01)`,
`cargo 1.98.1 (797e8a9bc 2026-08-05)`, active toolchain
`1.98.1-x86_64-unknown-linux-gnu` (pinned by `rust-toolchain.toml`),
`QUERVANT_TOOLCHAIN_POLICY_PASS version=1.98.1 manifests=16`,
`cargo-llvm-cov 0.9.1`, Python 3.12.3, disk 44% used.
`quervant-distributed` declares **no** features, so default and `--all-features`
affected-package scope are identical (verified from `cargo metadata`).

Baseline graphs were captured before any edit: core default, core all-features,
distributed features, plus `start-metadata.json`; hashes are in `log-hashes.md`.

## Mandatory pinned-library source proof (P0)

Read from the **actual resolved local crates** (paths from `cargo metadata`), never
from web snippets:

| # | Contract to prove | Source | Observation |
|---|---|---|---|
| a | `Timeout::poll` polls the inner future first | `tokio-1.53.3/src/time/timeout.rs` | The `Future for Timeout<T>` impl polls `me.value` first and returns `Poll::Ready(Ok(v))` on a ready inner value **before** `poll_delay` examines the timer, so a value ready at expiry wins unless checked explicitly. |
| b | `Streaming<T>` is `Stream<Result<T, Status>>`, is `Unpin`, and `message()` equals `poll_next` | `tonic-0.14.9/src/codec/decode.rs` | `impl<T> Stream for Streaming<T>`, `impl<T> Unpin for Streaming<T> {}`, and `message()` is `poll_fn(Pin::new(&mut *self).poll_next)`. Non-clean trailers set `State::Error(status)` yielding one `Err` then `None`. The generic `S: Stream + Unpin` seam therefore works directly; the authorized `Pin<Box<S>>` fallback was **not** needed. |
| c | Builder concrete type is storable and `tls_config` validates eagerly | `tonic-0.14.9/src/transport/server/mod.rs`, `.../server/tls.rs`, `.../server/service/tls.rs` | `Server::builder()` returns `Server<Identity>` which is `Clone`; `tls_config(self, cfg)` immediately calls `cfg.tls_acceptor()`, building `WebPkiClientVerifier` from the CA roots and calling rustls `with_single_cert(cert, key)`, which rejects unparsable DER and a certificate/key mismatch. |
| d | `serve_with_incoming_shutdown` ownership/continuation and signal path | `tonic-0.14.9/src/transport/server/mod.rs` (`serve_internal`) | Consumes `Server` and `incoming`; the accept loop selects the caller signal against `incoming.next()`, drops `incoming` on signal, signals per-connection watchers, awaits `signal_tx.closed()` and returns. Connection tasks are internal `tokio::spawn`s, so a completed future is the proof and dropping it on timeout proves nothing about them. |
| e | `tracing` Subscriber/Visit API surface | `tracing-core-0.1.36/src/subscriber.rs`, `field.rs`, `span.rs`; `tracing-0.1.44/src/subscriber.rs` | Required methods are `enabled`, `new_span`, `record`, `record_follows_from`, `event`, `enter`, `exit`; `Interest::sometimes()`/`never()`; `span::Id::from_u64`; `Event::record(&mut dyn Visit)`; `set_global_default`. |

Every prescribed strategy is implementable with the already-pinned versions; no
`M04` stop was needed and no dependency or architecture change was made.

## P1 correctness gate — challenge list

The full case map is in `test-traceability.md`. Before editing production code each
invariant was challenged with its literal counterexample:

| Challenge | Resolution |
|---|---|
| Vague transcript test that never drives a reader | `f1_c01`–`f1_c25` drive `ProbeReaderCore<ScriptedSource>` |
| `timeout_at` alone accepts ready data at expiry | `f1_c19`–`f1_c23` (already-ready, equality, one tick, gated ready/error) |
| Cancelled polled read silently becomes EOF | `f1_c24` (client) and `f1_n02` (real server) |
| Transport consumes the budget, then the tracker gets a fresh 5 s | `f1_s03` (4 s transport + 6 s tracker against one 5 s deadline) |
| Poisoned lifecycle lock reported as a clean drain | `f1_s06` + `f1_s07` |
| `MIIB` placeholder accepted as a real certificate | `f1_t02`/`f1_t03`/`f1_t04` |
| Local invalid input presented as authenticated remote error | `f1_e01`–`f1_e07` + `f1_n03` (zero dispatch at the real boundary) |
| Probe success without explicitly required capability 2, or a lenient ceiling | `f1_c16`–`f1_c18`, `f1_v02`, `f1_v04`, `f1_v05` |
| Negative logging test that passes because no logs exist | `f1_n05` asserts actual events first, then absence |
| A future method silently inheriting permissions | exhaustive `role_allows`; `f1_a01` enumerates all 10 pairs |

No contradiction with governing source was found; no `M19` stop was required. No
`M03` API adaptation beyond the direct `S: Stream + Unpin` seam was needed.
