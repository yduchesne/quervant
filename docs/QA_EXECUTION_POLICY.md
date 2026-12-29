# QA execution policy — change-aware verification

This policy owns change-aware execution scope; [TESTING.md](TESTING.md) owns test design and [RUST_TOOLCHAIN.md](RUST_TOOLCHAIN.md) owns compiler selection. The executable test suites and standard runner outcomes are authoritative. Historical qualification records are archival.

## Responsibilities

- Local: formatting, warnings-denied Clippy and docs for affected Rust scope; complete affected package unit/integration tests and >=85% line coverage of each changed production crate. Inspect uncovered changed behavior. Use coverage execution instead of an equivalent ordinary test run; distinguish genuinely different feature configurations. A combined run and package-specific reports are acceptable for multiple crates if equivalent.
- Hosted: canonical broad workspace regression and >=85% workspace production Rust line coverage, plus >=85% Distributed coverage reported from the same all-feature profiles. Default workspace tests run once; all-feature workspace tests run once under coverage; there is no duplicate ordinary all-feature suite. The all-targets inventory is retained. Python benchmark tests run once under branch coverage (>=85%). Rust 1.98.1 only.
- Real services: select actual production-boundary suites for changes that can affect their behavior; execute owning-plan targeted real-boundary acceptance locally and hosted applicable regressions. No fake substitutes, no deferral of safety prerequisites to release. Explicitly classify N/A. Full scheduled/dispatch runs exercise the existing standard CI suite, including real RustFS, adapters and Python, without timing.
- Documentation-only: applicable link/diff checks, no broad code tests or Rust setup if safe docs scope is proven. Executable tooling, dependency policy and source changes are not docs-only.
- Local and hosted test results are distinct. A change is ready for review when applicable local suites pass; completion requires selected hosted jobs and applicable test suites to succeed. Ordinary runner output and the CI run suffice. Do not require separate evidence ledgers, command receipts, log hashes, synthetic merge fixtures, or evidence-only commits. A required unavailable environment is BLOCKED, not PASS.

## Standard CI routing

The standard workflow lives in [`.github/workflows/ci.yml`](../.github/workflows/ci.yml). It triggers on every PR update (no workflow-level path filter), pushes to `main`, Sunday 09:23 UTC (`23 9 * * 0`) and explicit full dispatch. PR checks use the actual GitHub merge SHA; ordered parents must equal event base/head before the delta is trusted. Push checks use `before..after` on `refs/heads/main`. The complete local Git delta is read with rename detection disabled, both old and new paths, and no API changed-file lists.

The job roster and order are exactly:

| Job | Admission | Purpose |
|---|---|---|
| `scope` | Always | Classifier, deterministic QA tests, whitespace and documentation-link checks |
| `workspace` | `RPC`, `BENCHMARK`, `FULL` | Broad workspace tests, Clippy, docs and coverage |
| `etcd-catalog` | `RPC`, `FULL` | Real authenticated etcd v3.6.17 D02 single-member catalog acceptance, D03 three-member coordinator acceptance, D04-P1 provisioning acceptance, D04-D writer-grant allocation and D05 durable enrolment acceptance (`tests/etcd/run.sh`; five serial suites with fail-closed D05 discovery in both the integration and in-crate real fault targets, exact execution of each complete discovered name once, and independent fixture assertions) |
| `rustfs` | `FULL` only | Existing real-RustFS acceptance roster plus the D04-P2/D04-D/D04-E combined owned-etcd + RustFS runner covering publication initialization, cross-store grant allocation, operational owner installation and the D04-I cross-component publication cases (`tests/distributed/run-publication.sh`) |
| `benchmark-adapter-contract` | `BENCHMARK`, `FULL` | Existing adapter unit tests and Lucene compile |
| `python-benchmark-framework` | `BENCHMARK`, `FULL` | Existing Python benchmark suite, once under coverage |
| `rust` | Always evaluated | Required aggregator; no product test commands |

Exact guards:

```text
workspace:    needs.scope.result == 'success' && (scope == RPC || scope == BENCHMARK || scope == FULL)
etcd-catalog: needs.scope.result == 'success' && (scope == RPC || scope == FULL)
rustfs:       needs.scope.result == 'success' && scope == FULL
adapter:   needs.scope.result == 'success' && (scope == BENCHMARK || scope == FULL)
python:    needs.scope.result == 'success' && (scope == BENCHMARK || scope == FULL)
rust:      always(), needs every job above
```

`scope` runs `python3 tests/qa/classify.py --root "$PWD" --event-name "$GITHUB_EVENT_NAME" --event-path "$GITHUB_EVENT_PATH" --expected-head "$GITHUB_SHA" --github-output "$GITHUB_OUTPUT"`. It installs no Rust toolchain and runs no product build. The final `rust` job reads `toJSON(needs)` through an environment variable and runs [`check_gate.py`](../tests/qa/check_gate.py).

Classifier/test failure fails the required gate; it is not a scope choice. A selection defect never turns a failed or skipped selected job into success.

### Scope table

| Scope | Admission (regular tracked files only) | Workspace | RustFS | Adapter contract | Python benchmark | Separate bench build/scripts |
|---|---|---|---|---|---|---|
| DOCS | Only Markdown under `docs/` or root `README.md`, `AGENTS.md`, `LICENSING.md` | No | No | No | No | No |
| RPC | Retained enum for interface compatibility; D05-A retired the shared-path exception so no distributed path selects it | Yes | No | No | No | No |
| BENCHMARK | Only regular files under `benchmarks/` plus docs | Yes | No | Yes | Yes | Yes |
| FULL | Everything else; schedule, dispatch, unknown or unverifiable | Yes | Yes | Yes | Yes | Yes |

D05-A closed the historical RPC path exception. Every presently shared Distributed service, RPC transport, binary, build file, manifest/dependency, proto and test path selects `FULL` even when changed alone, including combinations with the root `Cargo.lock`. The `RPC` scope, the gate interface and verified-delta/fallback behaviour remain defined, but the classifier no longer emits `RPC` for any distributed path. Documentation-only deltas remain `DOCS`; benchmark-only deltas remain `BENCHMARK`; unknown or unverifiable deltas remain `FULL`. Matching still uses whole path boundaries, and this classifies changes; it never authorizes a dependency change.

The closed denylist of exact executable-input paths is currently empty. B02 found one executable benchmark input, `benchmarks/datasets/pr15a_v1.json` (`include_str!` in core benches/tests); the `benchmarks/` rule already selects the workspace for it. Any future docs or benchmark path consumed by an executable boundary must be added as an exact FULL path with its consumer named; matching is never by wildcard or suffix.

Mixed non-doc categories select FULL; docs never mask code. A lock-only change selects FULL. Schedule and dispatch select FULL unconditionally. A stacked/non-`main` PR selects FULL.

### Conservative fallback and hard failures

An unreadable event, invalid or mismatched HEAD, missing/empty/malformed delta, unsupported path/status/mode, symlink/submodule/type change, file-mode change or any other admission ambiguity selects `FULL` with a fixed reason and still runs whatever broad fallback checks are safe. This is a classification result, not permission to skip the selected jobs.

Whitespace errors, documentation-link failures, output-write failures, assertions, test failures and other implementation defects exit non-zero and publish no scope. The classifier never blanket-catches exceptions. The decision JSON log is stdout; `$GITHUB_OUTPUT` receives exactly one `scope=...` line only after all checks complete.

A valid comparison runs `git diff --check <base> <head> --`. When no comparison was admitted, the fallback checks the tracked checkout (`git diff --check`, `git diff --cached --check`, and `HEAD^1..HEAD` when a first parent exists) and records the range check N/A.

### Documentation-link check

[`check_docs.py`](../tests/qa/check_docs.py) validates **newly introduced** occurrences of literal inline local link targets in added/modified Markdown. Existing broken links are not relabeled. It ignores fenced code blocks, inline code spans, external URL schemes, fragment-only links, reference definitions and complex Markdown outside its narrow grammar. For supported cross-file `#L<n>` / `#L<n>-L<m>` anchors it verifies the target line count; heading slugs and other fragments remain a manual review item. New supported broken links fail the classifier. The final document review checks anchors and unsupported syntax manually.

## Required check and job semantics

The branch-protection context remains exactly **rust**. The final job is an aggregator, not another test runner: it runs with `always()` so skipped or failed dependencies are still evaluated. [`check_gate.py`](../tests/qa/check_gate.py) applies an independent literal table:

| Scope | workspace | etcd-catalog | rustfs | benchmark-adapter-contract | python-benchmark-framework |
|---|---|---|---|---|---|
| DOCS | skipped | skipped | skipped | skipped | skipped |
| RPC | success | success | skipped | skipped | skipped |
| BENCHMARK | success | skipped | skipped | success | success |
| FULL | success | success | success | success | success |

`etcd-catalog` retains `RPC` admission for interface compatibility, while D05-A
routes every shared Distributed path to `FULL`; this means a changed service,
transport, manifest, proto or RPC test always selects the real etcd suite and
the full workspace. `BENCHMARK`-only and `DOCS`-only changes still compile the
workspace without selecting the real etcd suite.

`scope.result` must be `success` and `scope.outputs.scope` must be one selected enum. Missing, failed, cancelled, malformed or unexpected jobs fail. An omitted job that actually ran (even successfully) fails routing policy. The gate prints `QA_GATE_PASS` only after every check; otherwise it prints a fixed `QA_GATE_FAIL` reason and exits non-zero. No `continue-on-error`, skipped-required-check success, or implicit truthiness is used.

## Commands and equivalence

The `workspace` and `etcd-catalog` jobs each resolve the pinned vendored `protoc` (`cargo fetch --locked` then `python3 tests/etcd/protoc-path.py` exported as `PROTOC`) before any Rust build, because the upstream `etcd-client` codegen requires it. The `workspace` job then runs, in order: the three repository toolchain/installer checks; `cargo fmt --all -- --check`; default and all-feature warnings-denied Clippy with `--locked`; one default `cargo test --locked --workspace --all-targets`; all-feature tests plus coverage; `cargo doc --locked --workspace --all-features --no-deps`; conditional benchmark build and script checks; `git diff --check`; and a lockfile-drift assertion.

| Evidence | Command |
|---|---|
| Workspace line floor and test execution | `cargo llvm-cov --workspace --all-targets --all-features --locked --no-cfg-coverage --fail-under-lines 85` |
| Same-profile JSON export (no tests re-run) | `cargo llvm-cov report --workspace --locked --json --summary-only --output-path "$RUNNER_TEMP/quervant-coverage.json"` |
| Distributed floor from that export | `python3 tests/qa/check_coverage.py --root "$PWD" --report "$RUNNER_TEMP/quervant-coverage.json" --package quervant-distributed` |
| Real etcd catalog, coordinator, provisioning, grant-allocation and D05 enrolment integration plus in-crate real faults | `bash tests/etcd/run.sh` (pinned official etcd v3.6.17; D02, D03, D04-P1, D04-D and then every discovered `enrollment_real_*` D05 case in both targets serially; empty, missing or duplicate discovery fails closed, each complete discovered name runs exactly once with `--ignored --exact`, every invocation must report exactly one passed and zero failed tests, and Cargo exit status is authoritative) |
| Combined D04-P2 authority initialization, D04-D cross-store grant allocation, D04-E owner installation and D04-I cross-component publication | `bash tests/distributed/run-publication.sh` (owned three-member etcd plus the current supervised read-only RustFS provider and capped worker default; `QUERVANT_FIXTURE_LEGACY_EXTERNAL=1` preserves the legacy owned-or-external pinned RustFS contract; serial `publication_etcd_rustfs`, D04-G2 and D04-I lib targets) |

`cargo llvm-cov report` only reads existing profiles; build-only flags such as `--all-features` are invalid for it and are not passed. The coverage tool's normal file exclusions are retained; this policy adds no exclusion regex. `check_coverage.py` uses integer LLVM line counts, rejects zero denominators, duplicate or untracked package files, sibling prefixes and traversal, and requires covered `src/` rows. It aggregates Distributed by covered/total lines, not by averaging file percentages.

The prior ordinary all-feature `cargo test` invocation is replaced by the all-feature coverage execution. The default test regime remains distinct because core/objectstore have meaningful feature graphs. The Python suite runs once under branch coverage; the duplicate plain pytest step is removed. Existing real-RustFS commands, image, repetitions, adapter tests, Lucene compile, Python CLI/configuration checks and separate benchmark script checks are retained when their scope is selected. No timing or host qualification is added.

`cargo bench --workspace --no-run` (with `--locked`) and `bash benchmarks/scripts/test-scripts.sh` are correctness-only and guarded to `BENCHMARK`/`FULL`.

## Running the classifier locally

The direct entry point is usable against any real Git worktree and a fixture event. It prints the decision JSON to stdout and, when requested, writes one scope line to the output file.

```sh
# PR merge checkout: base and head are the merge commit's ordered parents.
python3 tests/qa/classify.py --root "$PWD" --event-name pull_request \
  --event-path /tmp/quervant-event.json --expected-head "$(git rev-parse HEAD)" \
  --github-output /tmp/quervant-scope.out

# Push to main.
python3 tests/qa/classify.py --root "$PWD" --event-name push \
  --event-path /tmp/quervant-push-event.json --expected-head "$(git rev-parse HEAD)"

# Schedule/dispatch or an explicit full check.
python3 tests/qa/classify.py --root "$PWD" --event-name workflow_dispatch \
  --event-path /tmp/empty-event.json --expected-head "$(git rev-parse HEAD)"
```

Inspect the JSON `reason`, `head`, `base` and `paths` fields; a `FULL` reason is the conservative classification, while a `QA_SCOPE_FAIL`/non-zero exit means the classifier itself failed and no scope was published. Deterministic tests use temporary Git DAGs; they do not read the live event or mutate this checkout.

To request a full standard run after merge:

```sh
gh workflow run ci.yml --ref <approved-frozen-ref>
```

Dispatch has no inputs and always selects FULL. It is not a substitute for scheduled regression or owning-plan acceptance. Do not add a branch-specific push trigger or synthetic PR merely to observe a selective route.

## D01 example

Local: policy/version check; formatting; `cargo clippy -p quervant-distributed --all-targets --all-features -- -D warnings`; `cargo llvm-cov -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85`; `cargo doc -p quervant-distributed --all-features --no-deps`. Also execute the distinct default regime if different, record the feature graph and test admission. Include deterministic protocol/authentication/role/capability/error/size/concurrency/deadline/cancellation cases and real two-OS-process TCP RPC, bounded cleanup and core dependency isolation. Prove child profiles/actual RPC execution under coverage or run the specific real RPC test separately, not an entire redundant suite. Hosted workspace and Distributed coverage are required. Pure RPC changes admitted by the router select no RustFS/comparative/timing jobs; shared dependency changes that fail the lock proof select FULL.


## D04-A conditional-update evidence

The objectstore conditional-update extension has three distinct regimes:

| Evidence | Command |
|---|---|
| Provider-neutral contract and existing conformance | `cargo test --locked -p quervant-objectstore --test d04_conditional_contract` plus the existing objectstore conformance suite |
| Service-free S3 adapter wire behavior | `cargo test --locked -p quervant-objectstore --features s3 --test d04_s3_wire` (ordinary, non-ignored loopback HTTP/1.1 scripted endpoint) |
| Explicit real-RustFS conditional-update suite | `bash tests/rustfs/run-d04.sh` |

In the current D06-PRE-A0 supervised default, the owned fixture is a read-only digest-pinned RustFS provider container plus a capped worker container with finite tmpfs mounts (rootless Podman locally, Docker on hosted Ubuntu) and exact verified teardown; a supplied provider without a verified dedicated enforced boundary is refused before mutation. Historically this D04-A runner used a complete supplied `QUERVANT_RUSTFS_*` service without deleting it, or owned a unique digest-pinned local compose project and cleaned up only that project; `QUERVANT_FIXTURE_LEGACY_EXTERNAL=1` preserves that legacy supplied-service and owned-Compose contract. The legacy fixture declares no fixed `container_name`, so compose names the container inside its unique project and concurrent runs cannot collide. Partial configuration, missing container runtime, failed health, missing test binary and failed Cargo execution are non-zero failures. The real-RustFS suite is `#[ignore]`d in ordinary Cargo runs and is selected exactly once by the supervised `rustfs` CI job. `conditional_versioned_update` is a distinct default-off capability; the older `conditional_replace` capability does not enable it. This evidence does not establish provider IAM isolation, out-of-band rollback resistance, pointer codec correctness or publication reconciliation.

The objectstore all-feature line-coverage gate is the ordinary roadmap command `cargo llvm-cov --locked -p quervant-objectstore --all-targets --all-features --no-cfg-coverage --fail-under-lines 85`. It is met by the service-free suites: the fake/contract tests plus `crates/quervant-objectstore/tests/d04_s3_wire.rs`, which drives the real SDK against a bounded scripted loopback endpoint and therefore exercises the production adapter without a provider. `bash tests/rustfs/run-d04.sh` separately qualifies the pinned real RustFS service. `--include-ignored` is not a substitute for the roadmap coverage check and is not used to satisfy it; the wire fixture is a deterministic adapter boundary, not provider qualification. This does not weaken the 85% floor or the separate real-service runner.

## D04-B storage credential isolation evidence

D04-B qualifies provider-enforced principal separation on the pinned single-instance RustFS 1.0.7 image. It adds test fixtures and executable provider tests only; it does not add a production credential, grant, key-constructor or GC path.

| Evidence | Command |
|---|---|
| Fixture policy shape (ordinary, non-ignored) | `cargo test --locked -p quervant-objectstore --features s3 --test d04_credentials_rustfs u0` |
| Explicit real-RustFS credential isolation R1–R7 | `bash tests/rustfs/run-d04.sh` (runs D04-A and D04-B serially) |
| Focused D04-B R1 development run | `bash tests/rustfs/run-d04.sh --credential-smoke` |
| Focused D04-B R6 then R7 boundary run | `bash tests/rustfs/run-d04.sh --credential-boundary-smoke` (two exact ignored Rust tests, serially) |

The real suite provisions one disposable bucket plus a second owned probe bucket, three unique application IAM users and three uniquely named identity policies through the provider administration API; R6 adds one detached user and one detached policy as eligible deletion controls. It removes only owned resources. Fixture names, cluster/index identities and application IAM secrets are fresh OS-random 128-bit draws; the scratch directory is created owner-only at creation and request files use `create_new` mode `0600`. Root credentials are fixture-only and are used for provisioning, independent verification and cleanup; they never enter an application store, grant, pointer or log. The owned fixture draws its root secret with Python's `secrets` and keeps it out of arguments and logs; in the preserved legacy Compose mode it also discards both Compose startup streams so a failed startup reports only a fixed credential-free error. Positive controls use the production `S3ObjectStore`/`ConditionalObjectStore`; negative authorization probes use signed raw S3 REST calls so the adapter cannot mask a provider-policy defect. Ordinary raw requests use `curl --aws-sigv4`; the literal `../` traversal probe and its root controls use the vetted `aws-sigv4` signer with curl `path-as-is`. Response bodies and headers are capped at 1 MiB by both curl and the reading helper, and a missing or over-limit response is a transport error, not a provider denial. R6 requires direct `403 AccessDenied` for each eligible deletion and attachment and compares root IAM records after each attempt before root removes the detached controls. R7 requires a root copy-part control: a valid `200 CopyPartResult` permits three conditioned scoped copy-part denial probes, while definitive `501 NotImplemented` records only that this route is unavailable on the pinned provider. Other denials are followed by independent root re-reads of exact bytes and ETag/version; attempted creations are proven absent.

A provider that cannot enforce the approved create-only/pointer/isolation policy is a STOP, not permission to relax the policy, use root at runtime, add a trusted promotion fallback or substitute client-side checks. The suite's deliberate provider-behavior note is that a preconditioned multipart upload is an alternate create path whose completion re-evaluates `If-None-Match`; the tests prove it cannot replace an occupied protected object, including Authority intent/history and CURRENT. A valid Writer batch delete of the exact full canonical key must return HTTP 200 with exactly one parsed per-key `AccessDenied` for that key and no `Deleted` entry, backed by a root-only one-key control on a separate disposable key that returns HTTP 200 with the exact key in `Deleted` and root `NoSuchKey`; request-level `403` is not accepted as per-key evidence. The primary scoped raw `If-Match: *` CURRENT PUT requires direct `403 AccessDenied` with unchanged root-observed bytes/ETag, paired with a root `200` wildcard PUT that replaces the same present key and changes its ETag. Other CURRENT multipart and malformed-header cases have their own bounded rejection or fail-closed oracles; encoded/traversal variants are built from the full canonical filename and followed by root bytes/ETag verification. Every successfully initiated multipart upload is registered in a test-only root-abort guard immediately after its upload ID is parsed: the normal path requires 200/204 before disarming, and `Drop` makes one bounded best-effort attempt while unwinding without claiming that cleanup succeeded.

Pinned-provider qualification: RustFS 1.0.7 implements HTTP wildcard semantics for `If-Match: *` (the wildcard matches an existing representation). The maintainer-approved Authority CURRENT policy uses IAM string conditions to admit a single quoted nonempty tag shape; the provider's conditional write enforces equality to the current ETag. R1 requires the primary scoped wildcard PUT to return direct `403 AccessDenied` with unchanged root-observed bytes and ETag, and a final root wildcard PUT of the same request shape to return `200` and replace that present key with new bytes and ETag. Quoted lone star, empty, weak, unquoted and both comma-list raw PUT forms require direct `403 AccessDenied`. An internally quoted malformed raw PUT permits definite `400` syntax rejection or `403 AccessDenied`; wildcard multipart initiation permits `400`, `403` or `412`, or guarded initiation whose part fails or whose completion gets direct `403` after a successful part. Wildcard completion from a valid-token upload requires direct `403 AccessDenied`; comma-list completion permits `400` or `403`. These permitted branches are fail-closed evidence, not observed IAM denials. The prior full runner passed six D04-A and seven D04-B real tests (R1–R7), including R6 eligible detached-user/policy deletion and attachment denials and R7 bypass probes; that run preceded the stricter primary wildcard oracle and root control. When R7's root copy-part control returns a valid `200 CopyPartResult`, the test requires direct `403 AccessDenied` for Writer segment, Authority intent and Authority exact-token CURRENT copy-part requests, followed by checked aborts and root state checks; its separate definitive `501 NotImplemented` branch establishes only route unavailability. Root copy-part success alone is not scoped authorization evidence. An earlier R7 run recorded root literal traversal as `400 InvalidArgument` / `Invalid object key`, a provider key-path rejection rather than IAM proof. The passing R7 test accepts the scoped literal PUT only on direct `403 AccessDenied` or the same definitive path rejection, and independently confirms unchanged canonical segment bytes and ETag; the passing runner output does not identify which scoped branch occurred. Generic non-2xx responses, signature failures and transport errors are not authorization evidence. Duplicate `If-Match` fields were rejected with HTTP 403 `SignatureDoesNotMatch` before IAM evaluation, so that probe is fail-closed evidence only, not IAM proof. This remains single-instance fixture evidence; it does not establish production readiness, multi-node RustFS behavior, credential rotation, or completion of FP-002/GC-002.

The new target is `#[ignore]`d in ordinary Cargo runs and is selected exactly once by the `rustfs` CI job through `bash tests/rustfs/run-d04.sh`. It does not satisfy or replace the objectstore all-feature line-coverage gate, which remains the ordinary service-free `cargo llvm-cov --locked -p quervant-objectstore --all-targets --all-features --no-cfg-coverage --fail-under-lines 85`. Local success of R1–R7 is fixture evidence for the pinned provider; it does not establish production readiness, credential rotation, multi-node RustFS behavior, destructive GC, or completion of FP-002/GC-002.

## D04-P2/D04-D combined durable authority and grant evidence

D04-P2 implements `Coordinator::initialize_provisioning_shard`. It reuses D04-P1's fenced catalog plans, D04-C's canonical QPUB pointer and D04-A's `ConditionalObjectStore` contract. A fresh leader/catalog observation must report a `Commit` progress decision and an unset bit before one strict create of `pointer_key(shard)` with the exact `PublicationPointer::initial(shard)` bytes. After any create, conflict or unknown outcome it performs one fresh versioned read and accepts only the exact initial image. Only then does it submit the existing guarded progress transaction through `confirm_inner`. A confirmed bit, missing pointer/domain, malformed/noninitial/foreign pointer, unqualified adapter, stale leader, conflict and unknown outcome are fail-closed and never trigger a second create, CAS, overwrite, delete or false success.

| Evidence | Command |
|---|---|
| Deterministic branches, conflict/unknown reconciliation, missing confirmed authority, stale leadership and adapter capability rejection | `cargo test --locked -p quervant-distributed --all-features --lib initialize_` |
| Public pointer contract regression | `cargo test --locked -p quervant-distributed --all-features --test publication_contract` |
| Combined real etcd + pinned RustFS initialization, pre-admission and invalid-domain rejection, overlapping initializers, partial domains, crash window, lost create acknowledgment and complete-authority Finish | `bash tests/distributed/run-publication.sh` |
| D04-D cross-store grant allocation, exact replay and fail-closed missing/inconsistent authority on real services | `bash tests/distributed/run-publication.sh` (shared `publication_etcd_rustfs` roster) |
| Affected-package coverage | `cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85` |

The combined runner installs the pinned official etcd v3.6.17 release into its own temporary directory, exports `QUERVANT_D02_REAL_ETCD=1` and `QUERVANT_D03_REAL_ETCD=1`, resolves the pinned vendored `protoc` after `cargo fetch --locked`, and invokes `bash tests/rustfs/run-d04.sh --publication`. The RustFS runner retains authenticated readiness, exact owned cleanup and, in its legacy opt-in modes, the all-or-none five-variable `QUERVANT_RUSTFS_*` contract; the current default owned mode is the supervised read-only provider plus capped worker containers with finite tmpfs mounts (rootless Podman locally, Docker on hosted Ubuntu), while `QUERVANT_FIXTURE_LEGACY_EXTERNAL=1` preserves the legacy supplied-service (left running) or owned digest-pinned Compose project mode. The native Rust target starts and removes its own authenticated three-member etcd cluster, provisions one owned bucket plus one scoped Authority user/policy for one or two exact shard ordinals, and uses root credentials only for provisioning, independent bytes/ETag and raw-etcd observations, deliberate corruption and owned cleanup. The production path receives only the bucket-root `S3ObjectStore` with `conditional_versioned_update` explicitly qualified. A forwarding test wrapper counts versioned reads, ordinary gets, puts, strict creates, CAS and deletes, parks a strict create at a bounded one-shot pre-create boundary, and may hold or alter an acknowledgment around the real call; it never replaces the provider call. The target asserts the raw generation-1 progress bit, grant and recovery records, exact QPUB bytes and root ETags; both pre-admission rejections with zero provider reads/mutations; two overlapping initializers at independent absent-pointer pre-create boundaries after A's lease revocation, with exactly one strict create, B's single guarded progress transaction after its leader record and no stale-A success; partial-domain completion that preserves each seeded domain's full raw MVCC identity and creates only the missing domain plus bit; noninitial and confirmed-missing domains rejected without repair; a complete-bitmap Finish that rejects a missing pointer or recovery domain without a receipt or provider mutation; and a crash window in which the first Coordinator is dropped after the real create and before etcd progress, followed by a newly elected successor.

D04-D implements `Coordinator::allocate_writer_grant` as a metadata-only operation that reuses the durable allocation record and NORMAL gate established by D04-P1/P2, is fenced by exact etcd observations, and only reads the ObjectStore pointer. The combined roster's `publication_grant_allocation_is_cross_store_safe_on_real_services` case allocates a real grant against the scoped Authority store and then proves that the scoped store saw exactly one ordinary pointer read, no versioned read, put, swap or delete, while the real etcd transaction replaced only the canonical allocation key: the create revision is preserved, the version advances by one, the lease stays zero and the exact writer-epoch grant is written. The same test proves that the QPUB bytes and root-observed ETag are unchanged, that an exact latest-grant replay after a fresh read submits no second transaction and leaves the pointer untouched, and that a deleted pointer, a structurally closed noninitial pointer and an intact pointer with a missing etcd allocation each return the exact `MissingAuthority`/`InvalidAuthority` error with no etcd change and no pointer repair; node renewal remains valid throughout. The `publication_etcd_rustfs` roster includes this case, so `rustfs` acceptance covers initialization and cross-store grant allocation in the same serial combined target.

The runner exports an explicit bounded `RUST_MIN_STACK` for the combined orchestration future; that is a harness resource bound, not a product requirement or test relaxation. Local success qualifies the pinned single-instance RustFS configuration and the two-shard fixture only. As the historical D04-P2 qualification limit, that result did not establish arbitrary S3 endpoints, production IAM provisioning, controlled restore, all 1024 shards under real-service latency, owner installation, generation publication, recovery or activation paths then still future (D04-E/G/H/I), or out-of-band pointer/metadata rollback resistance (D14). D04-D cross-store grant allocation and D04-E owner installation were separately delivered later and carry their own evidence in the following sections; generation publication, recovery and activation remain future. A failed prerequisite, fixture or Cargo result is non-zero, never SKIP-success.

## D04-E operational owner installation evidence

D04-E implements `Coordinator::install_owner` as a trusted, Coordinator-initiated owner installation over the canonical QPUB pointer. It reuses D04-C's pure `install_owner` transition, D04-D's durable grant allocation and D04-A's `ConditionalObjectStore` contract. One bounded versioned read of `pointer_key(shard)` is followed by a fresh pinned catalog/control anchor and admission of only the exact latest durable grant for the current desired writer, incarnation, assignment revision and frozen schema/routing binding under the explicit generation-1 `NORMAL` recovery gate. A matching complete owner is an exact replay with no CAS. Otherwise at most one exact-token `compare_and_swap` is submitted. Every submitted outcome, including a provider-confirmed `Ok(())`, then permits at most one bounded read-only reconciliation and never falls back to the provider acknowledgment: exact requested ownership is reported only after one fresh pinned admission for the same shard/grant/generation, with the returned owner compared to the exact attempt. A higher owner is stale, a same-epoch mismatch/wrong state/generation is invalid, a definite conflict with an unchanged base is `Conflict`, an applied or unknown outcome with unchanged or unreadable authority is `AmbiguousWrite`, supersession is `StaleAssignment`, and a replaced leader is `NotLeader`. The installation finisher returns `AmbiguousWrite` without retaining a session when a submitted success observes an expired deadline or local proof at return, keeps `Deadline` only for an expired pre-submission exact replay, and never rewrites a tagged submitted error as `Deadline`. No path creates, deletes, blind-overwrites, refreshes a second token, writes etcd, publishes a generation, enters recovery or activates a writer. The result is an observation of ownership, not an activation token.

| Evidence | Command |
|---|---|
| Deterministic T1–T8 branches, CAS-order interleavings, reconciliation, installation-finisher deadline boundaries and cancellation | `cargo test --locked -p quervant-distributed --all-features --lib installation_` |
| Public result type and approved method signature | `cargo test --locked -p quervant-distributed --all-features --test publication_contract` |
| Real etcd + pinned RustFS R1–R4 install/replay, higher-epoch committed-descriptor CAS, two actual Coordinator CAS orders, stale grant/incarnation/leadership and lost acknowledgment | `bash tests/distributed/run-publication.sh` (shared `publication_etcd_rustfs` roster) |
| Affected-package coverage | `cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85` |

The combined runner remains the single `rustfs` CI invocation; D04-E adds no duplicate job or branch push trigger. R1–R4 run by default against the current supervised read-only RustFS provider and capped worker with the authenticated three-member etcd fixture and the scoped Authority store; `QUERVANT_FIXTURE_LEGACY_EXTERNAL=1` preserves the legacy owned-or-external five-variable pinned RustFS contract. `GuardedStore` gains one-shot pre-CAS/post-CAS pauses, an unknown-acknowledgment switch and a reconciliation-read failure switch. Ordinary versioned reads and every CAS call are forwarded to the production adapter; the injected read fault is the one exception, returning before adapter forwarding and before the wrapper read count increases, so that attempt is not provider evidence. R4 therefore confirms the applied bytes independently with root credentials. R1's complete committed descriptor is deliberately seeded by the fixture, then a real higher-epoch grant installed through the scoped store must preserve the whole descriptor through one genuine CAS. R2 runs both contenders through actual `install_owner` calls on separate Coordinator handles after real leader election and writer reassignment; the fixture never writes the competing successor pointer and the wrapper never implements a competing CAS algorithm. R2 also snapshots the raw etcd record map before the parked old invocation and after it reaches pre-CAS, takes a fresh raw etcd baseline after fixture setup, and compares raw records across each contender release and each successful installation, while requiring a root-observed ETag change for each successful CAS. R3 requires non-success after leader revocation while independently confirming whether the forwarded CAS applied. Local success is fixture evidence for the pinned single-instance provider and exercised topology only. It does not establish arbitrary S3 providers, multi-node provider behavior, D04-G publication history, D04-H controlled recovery, D05 activation or D14 rollback/GC safety.

## Milestones and preservation

PRE-D04-TEST replaces the D02/D03 log-validation gates with direct Rust assertions. The existing CI job `etcd-catalog` invokes `bash tests/etcd/run.sh` once for all five serial real suites (catalog, coordinator, provisioning, grant allocation and discovered D05 enrolment cases from both the integration and in-crate real fault targets). Discovery retains each complete test name, rejects empty or duplicate selections, and each name executes exactly once with `--ignored --exact`; an invocation whose ordinary libtest summary does not report exactly one passed and zero failed tests fails the runner, and Cargo exit status is propagated. `bash tests/etcd/run.sh --enrollment-smoke` resolves its positive-bind plus conflict/denial integration control and one in-crate lost-acknowledgment/fenced-conflict control from those complete discovered names with the same pinned setup. Use `bash tests/distributed/run.sh` locally when a complete ordinary-plus-real run without coverage is needed. For coverage, run the applicable ordinary package under `cargo llvm-cov` and run the real-etcd script separately; do not repeat an equivalent ordinary suite.

Full standard CI runs on a frozen release candidate and whenever owning safety plans require it (especially D04/D14/D15). D15 also requires real multi-node etcd/RustFS, correctness and failure matrices. The weekly schedule is regression surveillance, not release acceptance or a waiver. Explicit full comparative correctness, controlled real AWS and qualified performance evidence remain separately required where prescribed. Preserve all existing floors, provider qualification, adversarial oracles and historical results. No dependency or product behavior change is implied.

D04 and later plans must extend the router and applicable test suites before a new catalog, etcd, publication, writer, reader, query or stream boundary becomes executable. The former RPC path exception is closed; D05 and later shared distributed paths select `FULL` even when changed alone. Likewise, inspect real dependencies before allowing any skip when a docs or benchmark path becomes an executable input.

## D04-I cross-component publication qualification

D04-I qualifies the delivered publication path across the Authority, Writer,
Reader, Coordinator, etcd and RustFS boundaries. It adds test fixtures,
integrated real-boundary cases, bounded deterministic model exploration and
runner routing only; it changes no publication/recovery semantics, activation,
enrollment, ingestion, retention, restore or provider support.

| Evidence | Command |
|---|---|
| In-crate branch-local deterministic I2–I6 exploration, real allocation/installation/reconciliation operations, positive/negative guard controls and no-false-confirmation control | `cargo test --locked -p quervant-distributed --lib publication_i_model_ -- --test-threads=1` |
| Real etcd + pinned RustFS D04-I R1–R6 plus inherited D04-P2/D/E and D04-G2 cases | `bash tests/distributed/run-publication.sh` |
| Optional D04-I R2 incremental real-boundary smoke through the same service/toolchain setup | `bash tests/distributed/run-publication.sh --integration-smoke` |
| Affected-package coverage | `cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85` |

The combined runner remains the single `rustfs` FULL invocation and keeps its
pinned etcd 3.6.17, Rust/Cargo 1.98.1, Linux x86_64, pinned vendored
`libprotoc 31.1`, all-or-none five-variable `QUERVANT_RUSTFS_*` contract and
current supervised read-only provider plus capped worker topology (rootless
Podman locally, Docker on hosted Ubuntu, finite tmpfs mounts) with exact owned
cleanup; the explicit `QUERVANT_FIXTURE_LEGACY_EXTERNAL=1` opt-in preserves the
legacy supplied-service or owned digest-pinned Compose project contract. It also
retains fail-closed named-case discovery, serial execution and non-zero failure
propagation. The no-argument form
executes the inherited publication/recovery targets and then the D04-I
`publication_i_real_` cases. `--integration-smoke` verifies discovery of every
named D04-I case and executes only the exact R2 case. `tests/qa/test_workflow.py`
asserts both selections, argument rejection, missing-case failure and non-zero
Cargo propagation while preserving every prior target. No CI trigger, job or
required status is added.

The real fixture now provisions separately scoped Authority, Writer and Reader
identities, verifies each policy attachment before interpreting a denial, proves
Writer create/read on immutable data and denial on `authority/CURRENT`, and
proves Reader committed-data reads and denial on writes. After real
initialization it additionally proves the occupied-pointer authorization case:
with the policy attachment and Writer data path re-verified, a signed raw Writer
`PUT` to the initialized `authority/CURRENT` with the live quoted `If-Match`
token must be denied directly (403 `AccessDenied`) with unchanged root bytes and
ETag, while a root conditional replacement of a separate disposable object with
the same header shape succeeds. Integrated cases use one indexed-and-stored text
field, prepare through the scoped Writer, publish through the scoped Authority,
and independently materialize through the scoped Reader. Root credentials remain
fixture-only for provisioning, independent observation, deliberate fault setup
and owned cleanup.

The deterministic model is branch-local: each explored branch replays its own
durable `QPUB`, gate and allocation bytes into a private MVCC model and qualified
fake object store and drives the real grant, installation and read-only
reconciliation operations. Leadership has an operational effect: the model
expires the observed fake leader lease, elects a successor coordinator at a
higher term and requires the superseded coordinator's still-valid grant
operation to return the exact typed `NotLeader` with unchanged authority and
zero grant/provider mutation, after which the successor replays the durable
grant. Multiple withheld installation acknowledgments are kept as independent
records keyed by their exact successor revision; each resolves only through its
own real versioned authority read, so a second changed-owner lost
acknowledgment never overwrites the first and a later owner never resolves an
earlier installation. `BeginRecovery` continues from an already-durable
matching `FENCING` gate without rewriting it; the pure pointer operation guard
and the production durable-gate comparison are exercised as separate controls,
the latter in real R5 with a typed `OperationConflict`, zero forwarded CAS and
unchanged `QPUB`/gate/allocation bytes and versions. A required historical QHIS
that is missing or corrupt is a fail-closed `MissingMetadata`/`CorruptRecord`
classification that leaves the same applied attempt outstanding, and restoring
the exact proof in each returned faulted successor then reconciles that attempt
historically. Reconciliation classifies the complete typed result, including
the exact conflict winner, before any state or witness update. Its R4
counterpart keeps an applied lost-acknowledgment attempt unresolved across a
successor publication and only then confirms it from the exact QHIS; the real R4
case now reproduces that ordering with the provider fault switches,
root-observed bytes/ETags, both readers and an unchanged etcd image.

This evidence qualifies the pinned single-instance RustFS configuration and
exercised etcd topology only. The deterministic model is a bounded supplement,
not a proof about arbitrary S3 providers, multi-node RustFS, out-of-band
rollback, D05 activation or D14 retention/GC/restore. Those residual risks keep
their existing owners and gates, and D04 is not marked complete.

## D05-G2 host runner evidence

`bash tests/distributed/run-publication.sh` includes the D05-G2 production host
cases (`host_real_r01`–`host_real_r10`, the two real R05 negative controls
`host_real_r05_extra_dial_control_rejected_after_retry` and
`host_real_r05_skipped_wait_control_rejected_after_retry` from the
crate-internal lib target, and `host_process_r01` from the `host_process`
integration target). The parent retains the delegated child's sanitized
per-case outcomes and exact result via a validated private auxiliary artifact
directory rather than inferring PASS entries. `--host-smoke` verifies discovery
of every G2 case and executes exactly R05, both R05 negative controls, R06, R08,
R09, R10 and the stalled cached-control-channel recovery case
(`control::tests::etcd_channel_real::etcd_channel_real_stalled_transport_invalidates_cached_generation`).
That real case drives the production control backend over the owned
authenticated etcd fixture through the opaque TLS proxy's one-shot downstream
hold: a warm read adds zero physical dials, a stalled read/transaction/renewal
dropped at its caller deadline preserves the original typed outcome, evicts only
its matching generation and forces exactly one authenticated redial on the next
read; raw etcd independently proves unchanged read bytes, exactly one applied
write version/revision with read-only reconciliation and no replay, and the
original lease id/TTL/live proof with no stale live rewrite or fresh
registration. The oracle is limited to this pinned topology and proxy boundary;
the native guard tests cover pending timeout/task cancellation, stale
generation isolation, unpolled/pre-dispatch drops, completed-response deadline
checks, cold-miss serialization and mapped transport/authentication failures.
The runner builds the production binaries, keeps every inherited
D04/D05 target and case, executes G2 cases serially and fails closed on empty,
missing, duplicate, skipped or failed cases. It preserves the Codegrinder
artifact protocol and records each delegated G2 case exactly once. R05
validates its real host retry/connect phase through `validate_phase` with
logical connector and physical-dial attribution, and its two selected negative
controls assert the late per-attempt physical-dial and skipped-wait rejection
oracles through the real host child path. R10 requires a fresh authenticated
physical probe of the
exact current assignment before each fault trigger and closes a bounded
live-key transition watch through a fresh raw etcd revision barrier before
accepting the post-fault outcome, with an isolated owned test-only key watch
control proving the collector rejects a copied positive live-record PUT and
accepts a legal release PUT with clean DELETE. When a selected case fails, the
runner retains only its exact safe case ID and allowlisted repository-relative
panic source path with line/column; a bare `FAILED` line or ambiguous Cargo exit
remains `UNKNOWN`. The affected-package coverage command remains
`cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features
--no-cfg-coverage --fail-under-lines 85`; the real G2 service runner is separate
evidence for the pinned single-instance RustFS and owned three-member etcd
topology. Coordinator hosts are limited to the configured one-shard Authority
scope, and G2 serves Provisioned indexes only with no public mutation/query,
enrollment, recovery or general administration RPC.

## D05-H3 fenced activation transition evidence

D05-H3 implements the trusted `Provisioned -> Active` transition with a
dedicated, independently validated `ActivationTxn` route. One H2 evidence value
is consumed into a single guarded etcd transaction with exact desired/catalog/
denial/operation and checked grant/recovery range guards and exactly three
durable catalog writes (meta, Active index, Activate receipt). Replay, valid
Active no-op, changed-input conflict, definite compare conflict re-observation
and at-most-one bounded post-submission reconciliation preserve the distinction
between pre-submit deadline rejection and post-submit `AmbiguousWrite`. The
production host instruction is local-only, scope-checked and gated by the same
sole Coordinator turn, renewal admission, lifecycle transport and QPUB reader as
other trusted host operations. No external activation RPC or node interface is
added.

| Evidence | Command |
|---|---|
| Native activation transition T1–T11, route validation, H2 regressions and synthetic runner coverage | `cargo test --locked -p quervant-distributed --all-features --lib activation_` |
| Real etcd-only activation transaction and range-guard cases | `bash tests/etcd/run.sh` (discovers every ignored `activation_transition_real_etcd_*` lib case exactly once) |
| Combined real etcd + pinned RustFS host/transition R1–R8 cases plus inherited H2 and D04 rosters | `bash tests/distributed/run-publication.sh` (and delegated `bash tests/rustfs/run-d04.sh --publication`) |
| Synthetic runner artifact, roster, sanitization and missing/duplicate discovery tests | `python3 -m unittest discover -s tests/qa -p 'test_*.py'` |
| Affected-package coverage | `cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85` |

R4–R6 use a forwarding connector wrapper that parks the real activation
transaction after H2 and before forwarding, then injects a root-only first/last
grant or recovery rewrite (R4), exact participant denial (R5) or selected
leader lease loss (R6); R5/R6 separately verify the parked typed transaction's
canonical denial or leader mod/value/lease guards, prove the root-observed
fault precondition, and observe exactly one actual inner etcd submission whose
compare returns `succeeded=false`. The raw etcd catalog remains unchanged with
zero of three writes and root-observed QPUB bytes/ETags stay intact, while an
unrelated-prefix mutation still commits. Native T7 negative controls remove
only the denial or leader guard family from a disposable wire transaction: the
canonical transaction rejects with zero writes, the weakened wire transaction
commits exactly three writes, and the repaired typed route rejects it before
backend submission. R7
revokes the old leader lease while one real transaction is parked, elects a
successor, drops the successor's forwarded acknowledgment and proves exact
receipt reconciliation, raw catalog version/Active bytes/single immutable
receipt, replay, changed-input conflict and different-id no-op. R8 performs
generation publication, historical reconciliation, recovery barrier and new
epoch grant/owner transfer on the H3-transitioned index. Local success remains
fixture evidence for the pinned topology only; out-of-band metadata deletion or
rollback, arbitrary S3 providers, continued readiness and timing claims remain
outside this transition and owned by D14 or later qualification.

## D06-PRE-A0 fixture containment and cleanup policy

The existing real-service runners (`tests/etcd/run.sh`,
`tests/rustfs/run-d04.sh` and `tests/distributed/run-publication.sh`) share one
outer fixture supervisor (`tests/fixture/supervisor.py`).  The supervisor
enforces the inclusive 20,000,000,000-byte combined fixture ceiling with checked
arithmetic over declared provider/worker caps and reserves, a private capability
for nested attachment, a process-safe filesystem-identity lock, host/cgroup
capacity preflight, at-least-once-per-second anchor-derived sampling plus
phase-boundary sampling, and verified exact owned teardown.  Owned provider/worker storage uses verified
finite tmpfs caps and read-only roots with no runtime log capture or runtime
socket; the constrained worker executes prebuilt native test binaries and the
pinned etcd fixture.  Missing or unverifiable containment is an
`ENVIRONMENT_FAILURE` before launch.

The five-variable external RustFS mode remains a standalone legacy contract and
is never owned or deleted by the runner; bounded runs reject supplied providers
without a verified dedicated enforced boundary before mutation.  Explicit
legacy-mode test stubs are opted out with `QUERVANT_FIXTURE_LEGACY_EXTERNAL=1`.
Normal etcd-only cases run without RustFS in the capped worker.  Cleanup failure
always denies PASS while preserving the original outcome/reason and sanitized
case diagnostics, stderr reports current, sampled peak, conservative upper
bound, ceiling, residual bytes, affected store and cause; the sampled peak is
one shared monotone high-water value across phase and periodic observations,
frozen before session removal and finalized from the owner-held maximum after
sampler and runtime clients join, while missing capacity, accounting,
persistence or cleanup proof fails closed as a non-PASS `ENVIRONMENT_FAILURE`
and stale labeled resources are refused rather than reused or globally pruned.  The `rustfs` CI
job keeps its `FULL` guard and complete ordered target list through the single
supervised command `tests/rustfs/run-ci-supervised.sh`; no extra push trigger
or unbounded Actions service remains.
