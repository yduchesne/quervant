# D06 — Distributed ingestion implementation roadmap

version: 2
roadmap-revision: d06-v1
base-branch: main
command-timeout-seconds: 7200
merge-mode: auto
required-checks:
- rust

<!--
Operator-owned execution order after D06-ARCH merges. D01–D05 are external merged prerequisites, not entries in this roadmap. Use existing repository real-service runners; no Codegrinder fixture declarations. See docs/distributed/D06-ROADMAP-ASSESSMENT.md. All implementation units require independent review and hosted rust. Checks run on the original authorized checkout with the normal repository service setup; no automatic provider substitution or acceptance bypass. Scope is explicit Key/Keys, not query-targeted mutation.
-->

## D06-A: Canonical Core fingerprint and confirmed-base replay proof

### Status
PENDING

### Goal
Expose a narrow cluster-neutral stable batch fingerprint wrapper and exact committed-only batch replay lookup for the external writer, without changing Core standalone APIs/behavior, formats or prior digest bytes. The helper must distinguish matching durable, absent and conflict without using volatile or unconfirmed state. Use the D04 externally verified base; no distributed dependency or publication claims. Add the real external-boundary regression to the existing combined runner.

Apply docs/distributed/D06-INGESTION-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main. Proceed only after D06-ARCH and dependencies merge. Preserve standalone Core, D04–D05 safety, existing QA and required hosted rust context. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Plans resolve implementation design and exact test commands before coding, incl. any newly affected crate and distinct feature regimes. Apply complete affected-crate checks under QA in addition to the mandatory Checks below, no substitute for any mandatory command. Own real runner registration where behavior first becomes executable. Repair ordinary in-scope failures and rerun affected gates until PASS; escalate only evidenced blockers or actual architectural conflicts. Codegrinder owns verification, independent review, publication, hosted CI and merge.

### Dependencies
- none

### Acceptance
- Golden current-main fingerprint vectors for all explicit actions, target order including raw duplicate Keys, preconditions, field states and typed values; preserve existing selector and QueryUpsert fingerprints and historical sidecar decoding. Token does not participate in the batch digest. Distinct valid payloads used by D06 produce distinct tested fingerprints.
- Committed-only lookup returns original actual response, matching fingerprint and containing base identity, not a claimed original generation; reject wrong payload and missing token. Test fresh Empty, pending mutation, refresh, local prepared-but-unconfirmed commit, exact confirmed commit, later generation containing replay, close/reopen on authoritative base, and failed preparation.
- Tokened semantic no-op includes the replay outcome or fails closed; no NoChange shortcut may falsely establish durable replay. With a tiny replay capacity, existing exact replay remains available while new admission fails. Revisions/tombstones retain byte and behavioral compatibility.
- Actual pinned RustFS external writer through the D04 combined fixture exercises confirmed-base replay after fenced publication and cold reopen, including unconfirmed candidate exclusion. Native tests cover every distinct stage; assert no publication, rewrite, segment upload or generation advance for warm exact replay. Extend owned runner discovery and select it in standard CI, preserving all existing cases.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo clippy --locked -p quervant-core --all-targets --all-features -- -D warnings
- cargo llvm-cov --locked -p quervant-core --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-core --all-features --no-deps
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D06-B: Content-bound distributed request and deterministic explicit-key partition

### Status
PENDING

### Goal
Implement the transport-neutral D06 request/response types, strict structural preflight, pure token builder/verifier and deterministic shard partitioner from architecture §§3–4 and 8. Only produce plans, never perform I/O or admit writes. Provide exact bounded result shape and typed failure taxonomy for later units.

Apply docs/distributed/D06-INGESTION-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main. Proceed only after D06-ARCH and dependencies merge. Preserve standalone Core, D04–D05 safety, existing QA and required hosted rust context. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Plans resolve implementation design and exact test commands before coding, incl. any newly affected crate and distinct feature regimes. Apply complete affected-crate checks under QA in addition to the mandatory Checks below, no substitute for any mandatory command. Own real runner registration where behavior first becomes executable. Repair ordinary in-scope failures and rerun affected gates until PASS; escalate only evidenced blockers or actual architectural conflicts. Codegrinder owns verification, independent review, publication, hosted CI and merge.

### Dependencies
- D06-A

### Acceptance
- Use D02 RoutingTopology::route exactly; stable logical identity from cluster/index/schema digest/routing, no placement or mutable name. Golden identity/partition vectors use the versioned SHA-256 domains and lengths; same complete token changing one field, key on a disjoint shard, order, duplicate, precondition, principal, index or routing conflicts before dispatch. New nonce+digest is a new request; no opaque ID alias.
- Reject empty, Query/QueryUpsert even on one shard, multi-unique-key non-Delete prior to partition, explicit document key mismatch, unsupported atomicity and request-wide budgets. Core Query fingerprint remains covered by A. SHARD partition preserves exact target variant, raw occurrences and original command order; whole-request atomicity permits exactly one shard.
- Deterministically retain original ordinal map and derive Core token from complete request and exact shard digest. Independent per-key route oracle, mixed Keys delete plus overlapping ordered commands, duplicate occurrences, conditional operations, stable retries and changed placement. Assert malformed or over-budget input produces no executable plan.
- Bound bytes, counts, object/value nesting, shard fanout and worst-case response before dispatch with checked arithmetic; no per-key catalog lookup, full payload copy per shard or unbounded queue. Check counts and allocation ownership deterministically; require one fingerprint per original request plus each bounded sub-batch.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check

## D06-C: Publication-bound writer results and durable replay

### Status
PENDING

### Goal
Extend the D05-F2 private writer operation in its existing lane so a validated tokened shard batch carries the actual Core response through exact pending publication, authoritative reconciliation and committed-only replay. Do not introduce asynchronous ingress or a new writer path. Preserve original no-batch private probe/reconciliation and old tests.

Apply docs/distributed/D06-INGESTION-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main. Proceed only after D06-ARCH and dependencies merge. Preserve standalone Core, D04–D05 safety, existing QA and required hosted rust context. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Plans resolve implementation design and exact test commands before coding, incl. any newly affected crate and distinct feature regimes. Apply complete affected-crate checks under QA in addition to the mandatory Checks below, no substitute for any mandatory command. Own real runner registration where behavior first becomes executable. Repair ordinary in-scope failures and rerun affected gates until PASS; escalate only evidenced blockers or actual architectural conflicts. Codegrinder owns verification, independent review, publication, hosted CI and merge.

### Dependencies
- D06-B

### Acceptance
- Before revision checks consult confirmed-base exact replay. NoChange without confirmed token proof cannot yield DURABLE. For fresh admission, retain original responses and exact batch token with pending attempt/intent; associate only with its own generation, digest and publication ID. No fabricated per-key results.
- Native deterministic tests cover Confirmed, ReconciledCurrent, ReconciledHistorical, Conflict, Rejected, OutcomeUnknown, failed local confirmation, malformed/misaligned responses and pre/post-dispatch cancellation. A historical commitment proves durability only, never reopens obsolete admission; prior uncertainty cannot be erased by fresh denial.
- Preserve one pending candidate, fence/recovery logic, exact scope revalidation, immutable history and trusted reconciliation. Reject invalid/misrouted input and stale writer before Core mutation. Recover same token on successor verified base; test no duplicated revisions or publication on retry.
- Actual etcd and RustFS tests exercise apply-publication-bound response, crash/lost CAS acknowledgment, replay after takeover, original response/ordinal equality and oracle of manifest/document/revision/replay state. Warm replay calls no upload or new CAS; real tests registered at introduction.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D06-D: Owned admission and bounded asynchronous acknowledgment

### Status
PENDING

### Goal
Add the bounded node job supervisor/handle across the existing D05 writer lanes. Support earliest ACCEPTED notification after actual Core admission and foreground wait for DURABLE, with ongoing owned work under admission and lease deadlines. No RPC or coordinator fan-out. Do not detach tasks or weaken revocation.

Apply docs/distributed/D06-INGESTION-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main. Proceed only after D06-ARCH and dependencies merge. Preserve standalone Core, D04–D05 safety, existing QA and required hosted rust context. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Plans resolve implementation design and exact test commands before coding, incl. any newly affected crate and distinct feature regimes. Apply complete affected-crate checks under QA in addition to the mandatory Checks below, no substitute for any mandatory command. Own real runner registration where behavior first becomes executable. Repair ordinary in-scope failures and rerun affected gates until PASS; escalate only evidenced blockers or actual architectural conflicts. Codegrinder owns verification, independent review, publication, hosted CI and merge.

### Dependencies
- D06-C

### Acceptance
- One admitted job per shard, node cap eight, one duplicate waiter per shard; reserve resources and response bytes before dispatch; same exact token attaches/resolves, competing tokens yield typed overload/pending. Deterministic simultaneous barriers prove cap and exactly-once resource release, no uncharged work, no lock held over Core/I/O.
- Cancellation before and after admission, disconnect, timeout, membership loss, drain, shutdown and pending ambiguity: maintain exact job/operation binding, prevent resurrection by late callback, settle or quarantine actual resources and preserve D05 proof/recovery. ACCEPTED is volatile; no local refresh or upload is durable.
- Assert stage-specific result and actual Core response. Job continues after acknowledged ACCEPTED inside its own bounded deadline; lost process may lose volatile state and original token retry succeeds or reconciles. No false REJECTED after possible submission. Subsequent retry can request higher level.
- Real combined runner exercises early accepted then durable, after-admission process/job loss and cancellation plus same-token duplicate with stopped publication boundary. Assert one committed application when appropriate, actual no-effect proof or unknown otherwise, and retained D05 stale-writer/cleanup tests.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D06-E: Read-only catalog and current writer route selection

### Status
PENDING

### Goal
Implement the Indexing Coordinator's read-only D02/D03/D05 selection and narrow RBAC, stable index authorization context and trusted per-incarnation endpoint bindings. Selection is a hint only; no writer calls, grants, new catalog writes, or control-plane coordination.

Apply docs/distributed/D06-INGESTION-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main. Proceed only after D06-ARCH and dependencies merge. Preserve standalone Core, D04–D05 safety, existing QA and required hosted rust context. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Plans resolve implementation design and exact test commands before coding, incl. any newly affected crate and distinct feature regimes. Apply complete affected-crate checks under QA in addition to the mandatory Checks below, no substitute for any mandatory command. Own real runner registration where behavior first becomes executable. Repair ordinary in-scope failures and rerun affected gates until PASS; escalate only evidenced blockers or actual architectural conflicts. Codegrinder owns verification, independent review, publication, hosted CI and merge.

### Dependencies
- D06-B

### Acceptance
- Resolve only explicit authorized Active stable IndexId at a fresh linearizable view. Bind frozen schema digest/version and routing, exact desired WriterIntent, live incarnation and valid enrollment/no denial, enabled roster and exact trusted endpoint/pin. Reject ambiguous, missing, stale, wrong cluster, revoked, malformed or draining target and incompatible configuration.
- Read-only privileges cover the minimal required catalog, control and enrollment reads; actual authenticated etcd denies grant/control/catalog/lease writes, unrelated credentials and unauthorized scopes. Neither indexing coordinator nor public client can access Authority pointer credentials. No new global registry or request-time metadata writes.
- Native and real etcd tests cover election/restart, placement/incarnation replacement, stale/mismatched proofs and rename without route change. Bound point reads and grouping by request/shard (not per key); no full history scans; no cached observation authorizes fresh write.
- Extend existing tests/etcd/run.sh discovery and applicable hosted selection; exact real new case names execute once, preserving all inherited cases.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/etcd/run.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D06-F: Lossless versioned mutation wire contracts

### Status
PENDING

### Goal
Implement protocol-neutral typed wire conversion and explicit protobuf messages, frozen PLAN-assigned tags and semantic code mapping for public and internal shard requests/replies in §6. Keep all production capabilities/listeners disabled. Share conversion with the later HTTP adapter rather than define alternative semantics.

Apply docs/distributed/D06-INGESTION-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main. Proceed only after D06-ARCH and dependencies merge. Preserve standalone Core, D04–D05 safety, existing QA and required hosted rust context. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Plans resolve implementation design and exact test commands before coding, incl. any newly affected crate and distinct feature regimes. Apply complete affected-crate checks under QA in addition to the mandatory Checks below, no substitute for any mandatory command. Own real runner registration where behavior first becomes executable. Repair ordinary in-scope failures and rerun affected gates until PASS; escalate only evidenced blockers or actual architectural conflicts. Codegrinder owns verification, independent review, publication, hosted CI and merge.

### Dependencies
- D06-B

### Acceptance
- Golden v1 request/response vectors; round trip all supported Core field states/types including typed JSON numbers, IP/CIDR, geo, timestamps, signed/unsigned and negative zero; preserve order, repeated keys, patch variants, presence and precondition and full fingerprint. No silent map duplicates, lossy numeric coercion or default unknown enum.
- Reject malformed, unsupported query payload, unknown relevant discriminants, invalid lengths/nesting, duplicate fields/ordinals, missing variants, bad identity/correlation and oversized body/response before application. Test decode bounds and per-shard response correlation including partial/unknown outcomes, no arbitrary unbounded nested data.
- V1 gRPC tags and errors frozen in detailed plan and documented by code; D01/Authority/lifecycle untouched. No new advertised capability yet, no service dispatch. Test independent expected bytes and typed roundtrip, not encoder self-comparison alone.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check

## D06-F2: Authenticated Search Node shard mutation endpoint

### Status
PENDING

### Goal
Bind capability 6 to the isolated Search Node ApplyShardBatch method through the existing node lifecycle job owner. Add real Tonic/Prost client/server and strict role/index-scoped authorization. Keep public ingress, visibility and independent Indexing Coordinator host closed.

Apply docs/distributed/D06-INGESTION-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main. Proceed only after D06-ARCH and dependencies merge. Preserve standalone Core, D04–D05 safety, existing QA and required hosted rust context. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Plans resolve implementation design and exact test commands before coding, incl. any newly affected crate and distinct feature regimes. Apply complete affected-crate checks under QA in addition to the mandatory Checks below, no substitute for any mandatory command. Own real runner registration where behavior first becomes executable. Repair ordinary in-scope failures and rerun affected gates until PASS; escalate only evidenced blockers or actual architectural conflicts. Codegrinder owns verification, independent review, publication, hosted CI and merge.

### Dependencies
- D06-D
- D06-E
- D06-F

### Acceptance
- Per-call authenticated IndexingCoordinator role plus explicit configured scope/pin and exact request correlation. Client cannot provide grant, arbitrary writer or authorization identity. Reject other roles, invalid identity, stale assignment/incarnation, wrong shard, payload/digest/ordinal mismatch, wrong routing/schema/lifecycle before Core. Recheck actual current proof, not route hint.
- Reuse existing D05 writer scope and publication transport; no bypass to Core or pointer. Map accepted, durable, rejected, not attempted and unknown precisely; malformed/mismatched/lost post-dispatch reply is unknown, never a fresh safe rejection. Duplicate exact requests use owned pending/replay semantics.
- Endpoint-specific limits, bounded active calls and cancellation, no D01 or Authority capability drift; test real cross-process mTLS, wrong-role/pin/index, payload limits, deadline/disconnect, exact-batch application, and sender retry after lost reply with actual committed contents.
- Real etcd/RustFS process tests use production service path and node/job owner with scoped credentials (not direct fixture Core calls); extend combined runner and standard selection.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D06-G: Indexing Coordinator fan-out and truthful aggregation

### Status
PENDING

### Goal
Compose pure preflight, read-only route selection, node client and bounded fan-out into the shared transport-independent MutationService. Support ACCEPTED/DURABLE; return typed unsupported for SEARCHABLE until H. No production public listeners yet. Keep coordinator stateless.

Apply docs/distributed/D06-INGESTION-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main. Proceed only after D06-ARCH and dependencies merge. Preserve standalone Core, D04–D05 safety, existing QA and required hosted rust context. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Plans resolve implementation design and exact test commands before coding, incl. any newly affected crate and distinct feature regimes. Apply complete affected-crate checks under QA in addition to the mandatory Checks below, no substitute for any mandatory command. Own real runner registration where behavior first becomes executable. Repair ordinary in-scope failures and rerun affected gates until PASS; escalate only evidenced blockers or actual architectural conflicts. Codegrinder owns verification, independent review, publication, hosted CI and merge.

### Dependencies
- D06-F2

### Acceptance
- Validate complete request and whole token before dispatch of any sub-batch; whole-atomicity cross-shard, changed token across disjoint shard sets, Query/QueryUpsert, invalid structure/limits generate zero shard dispatches. Preserve original command and per-key outcomes with deterministic mapping.
- Bound per-request and global fanout, byte reservations, deadlines, retry attempts and cancellation. No blind retry of an uncertain publication; only exact original token on fresh proven eligible writer within retry policy. Return all planned shards with precise statuses; no rollback or global success when partial.
- Two shards: one DURABLE and one precondition reject; replay original request after coordinator loss and changed owner, no revision advance of durable shard, correct conditional result, original token and routing unchanged. Not-attempted is scoped to current invocation, later denial does not erase earlier uncertainty.
- Real authenticated etcd/RustFS through actual internal network endpoints and a restartable shared application service: multi-shard insert, update/replace, Keys delete, disjoint collision (zero dispatch), mixed outcomes, cancellation after partial dispatch and lost response. Compare actual authoritative manifests and documents using independent oracles. Assert no per-key RPC/etcd calls, one shard dispatch for ordinary batch, no duplicate publication in warm replay, resource ceilings.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D06-H: Durable-to-searchable acknowledgment through real reader proof

### Status
PENDING

### Goal
Add capability 7 on the separate mutation endpoint and compose bounded visibility selection/probing in shared service; honor SEARCHABLE minimum only after genuine eligible exact-generation reader observation under §7. No query dispatch or general snapshot API.

Apply docs/distributed/D06-INGESTION-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main. Proceed only after D06-ARCH and dependencies merge. Preserve standalone Core, D04–D05 safety, existing QA and required hosted rust context. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Plans resolve implementation design and exact test commands before coding, incl. any newly affected crate and distinct feature regimes. Apply complete affected-crate checks under QA in addition to the mandatory Checks below, no substitute for any mandatory command. Own real runner registration where behavior first becomes executable. Repair ordinary in-scope failures and rerun affected gates until PASS; escalate only evidenced blockers or actual architectural conflicts. Codegrinder owns verification, independent review, publication, hosted CI and merge.

### Dependencies
- D06-G

### Acceptance
- Reader must be actual activated D05 local handle, fresh exact slot/incarnation and valid manifest, eligible enrolled Assign, not Empty or stale report/health. Require containing generation or verified later generation on same authoritative lineage under the architecture's conservative fresh CURRENT/actual-reader exact match. A lagging reader may yield visibility pending. Preserve D04 Authority-only history permissions; reject wrong digest, wrong shard, stale or drained reply.
- Retain DURABLE and typed visibility pending on lag, outage, deadline or loss of eligibility; no false mutation failure and no cross-shard snapshot claim. Independently test later readiness regression without weakening durability. Replayed older batch may use verified later containing generation.
- Use per-call scoped IndexingCoordinator authentication, capacity and correlation, no arbitrary generation open or remote pin and no changes to capability 5. Native exact proof and deterministic lag/drain/replacement race tests; bound visibility probes and use one overall deadline.
- Actual real etcd/RustFS and process tests, reader behind then independently activates from cold cache, subsequent eligible observation and later failure; concurrent publication/reader replacement; oracle actual materialized documents/generation, no SEARCHABLE while only writer-local state or stale control report exists.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D06-I: Public native gRPC mutation adapter

### Status
PENDING

### Goal
Implement public MutationService/ApplyBatch adapter on a distinct TLS listener with separate explicit client binding and shared authorization/application service. Test using production entry points in processes; no production host configuration activation until K.

Apply docs/distributed/D06-INGESTION-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main. Proceed only after D06-ARCH and dependencies merge. Preserve standalone Core, D04–D05 safety, existing QA and required hosted rust context. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Plans resolve implementation design and exact test commands before coding, incl. any newly affected crate and distinct feature regimes. Apply complete affected-crate checks under QA in addition to the mandatory Checks below, no substitute for any mandatory command. Own real runner registration where behavior first becomes executable. Repair ordinary in-scope failures and rerun affected gates until PASS; escalate only evidenced blockers or actual architectural conflicts. Codegrinder owns verification, independent review, publication, hosted CI and merge.

### Dependencies
- D06-H

### Acceptance
- Strictly separate public client identity from internal roles; allowlisted leaf maps stable principal and permitted exact IndexIds, no wildcard or user-supplied identity. Authentication and authz before dispatch. Token principal binding survives credential rotation with same approved identity only.
- Exact public request/response mapping preserves all Core values and result states; malformed body, unauthorized, token conflict and overload use typed preflight errors; valid partial/unknown outcomes remain structured semantic response, not bare gRPC error or false success.
- Production Tonic/Prost boundary tests (real TLS, separate processes) exercise authorized mutation, denial, field roundtrip, oversized/invalid requests, lost reply, same-token higher acknowledgment replay and partial response via real services. Assert no internal endpoint exposed by public service.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D06-J: Public HTTPS JSON adapter and protocol parity

### Status
PENDING

### Goal
Expose HTTPS POST /v1/mutations:applyBatch with the exact tagged JSON contract, same shared client authorization, token helper and application service. Freeze schema in reviewed plan; no second planner or mutation implementation. Test the real listener before production host activation.

Apply docs/distributed/D06-INGESTION-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main. Proceed only after D06-ARCH and dependencies merge. Preserve standalone Core, D04–D05 safety, existing QA and required hosted rust context. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Plans resolve implementation design and exact test commands before coding, incl. any newly affected crate and distinct feature regimes. Apply complete affected-crate checks under QA in addition to the mandatory Checks below, no substitute for any mandatory command. Own real runner registration where behavior first becomes executable. Repair ordinary in-scope failures and rerun affected gates until PASS; escalate only evidenced blockers or actual architectural conflicts. Codegrinder owns verification, independent review, publication, hosted CI and merge.

### Dependencies
- D06-I

### Acceptance
- Strict typed JSON with explicit variants, exact wide numbers/timestamps and finite floats including negative zero, distinct null/empty/absent, ordered patches and command keys, bounded nesting and duplicate-property rejection. Semantics and digest exactly equal to gRPC for equivalent request.
- HTTP status and typed response semantics match §6; structured partial/unknown/DURABLE visibility pending remain distinct. Invalid authentication/index/shape/token/bounds invokes no shard work; preserve complete semantic reply and retry guidance.
- Cross-process HTTPS/gRPC parity using actual etcd/RustFS: same token and request across protocols returns original result and never republishes; changed payload conflicts. Test wrong TLS identity, request size/decode limits, deadline/disconnect, exact status mappings and actual committed manifests/documents.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D06-K: Independent production Indexing Coordinator host

### Status
PENDING

### Goal
Add independently deployable quervant-indexing-coordinator binary/config and opt-in node mutation endpoint wiring. Compose the actual production ingress, route source, shard clients, visibility path and D05 host supervisor; no new control-plane authority. Document operator-provisioned setup and limits.

Apply docs/distributed/D06-INGESTION-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main. Proceed only after D06-ARCH and dependencies merge. Preserve standalone Core, D04–D05 safety, existing QA and required hosted rust context. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Plans resolve implementation design and exact test commands before coding, incl. any newly affected crate and distinct feature regimes. Apply complete affected-crate checks under QA in addition to the mandatory Checks below, no substitute for any mandatory command. Own real runner registration where behavior first becomes executable. Repair ordinary in-scope failures and rerun affected gates until PASS; escalate only evidenced blockers or actual architectural conflicts. Codegrinder owns verification, independent review, publication, hosted CI and merge.

### Dependencies
- D06-J

### Acceptance
- Validate stable identity, cluster/native etcd IDs, read-only credentials, scope, trusted node/incarnation pins/DNS, unique listeners and bounded caps before binding. Keep old configurations and disabled endpoints backward compatible; cannot silently enable without complete config. No secrets or fixture root credentials in service logs.
- Only enabled v1 endpoints advertise their own capabilities. Node and indexing coordinator own bounded jobs/tasks and cancellation; shutdown closes new admission, joins/settles actual work and does not discard unresolved ownership. Existing Coordinator leadership and Search Node renewal independent of data-plane saturation.
- Real launched production binaries with authenticated scoped etcd and pinned RustFS, two logical shards and independent reader/writer slots. Native gRPC and HTTPS smoke through public ingress; exact token replay, restart, cold reader visibility, invalid config and wrong privilege negative tests. Assert real document/revision/authority state and resource cleanup, no test substitute host.
- Standard runner owns new D06 process cases; retain one hosted rust aggregate and all preexisting suite/job coverage. Document operational configuration, endpoint policy, safe unsupported scope and stable same-token retry.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/etcd/run.sh
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D06-L: End-to-end distributed ingestion fault qualification

### Status
PENDING

### Goal
Integration qualification only: compose all merged D06 contracts through actual production binaries and standard runners. Tests, fixture isolation and runner wiring are in scope, including colocated tests; production defect requires separately reviewed correction. No benchmarks or unrelated feature changes.

Apply docs/distributed/D06-INGESTION-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main. Proceed only after D06-ARCH and dependencies merge. Preserve standalone Core, D04–D05 safety, existing QA and required hosted rust context. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Plans resolve implementation design and exact test commands before coding, incl. any newly affected crate and distinct feature regimes. Apply complete affected-crate checks under QA in addition to the mandatory Checks below, no substitute for any mandatory command. Own real runner registration where behavior first becomes executable. Repair ordinary in-scope failures and rerun affected gates until PASS; escalate only evidenced blockers or actual architectural conflicts. Codegrinder owns verification, independent review, publication, hosted CI and merge.

### Dependencies
- D06-K

### Acceptance
- Execute full accepted/durable/searchable, one-shard Core parity (insert/upsert/delete/replace/patch, revision preconditions, tombstone/recreate, duplicates), mixed-shard ordered Keys delete, partial failure and exact original outcome replay across coordinator/process restart. Assert actual committed documents, revisions, replay rows, exact authoritative manifests/pointers, and independent reader state.
- Fault matrix: lost pre/post-publication reply, ambiguous CAS, old CAS wins before successor installation, delayed stale writer after successor fence, lease/quorum partition, scoped provider outage, new writer cold reopen, reader lag/drain, accepted process death, client disconnect and retry across public gRPC/HTTPS. All uncertainty remains explicit until proven; no duplicate application or false searchable acknowledgment.
- Reject globally unsupported Query/QueryUpsert, cross-shard whole atomicity, changed full-token request even for disjoint shards, unauthorized index/role, oversized/raw duplicate budget and unsupported version; prove zero dispatch and zero writes for preflight failures. Partial post-dispatch failure preserves prior durable shards.
- Stress deterministic barriers for global/per-peer/per-shard queues, byte accounting, retry cap, publication counters and task/resource cleanup. No elapsed-time throughput gate, no qualification ledger or custom result validator. All required real test cases discover and run exactly once under standard runners with actual authenticated processes, scoped provider and independent oracle; failures/zero tests block.
- All predecessor implementations and required CI are merged. Preserve all older gates; no architecture/contract changes in qualification. D06 closeout is maintainer-owned after actual merge and independently verified results; do not claim v0.2 or deferred functionality.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/etcd/run.sh
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'
