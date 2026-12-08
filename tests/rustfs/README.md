# RustFS harness foundation (PR 3)

This directory holds the **opt-in, reproducible RustFS harness foundation**
introduced by PR 3. It is **not** a production S3/RustFS adapter test and does
not establish S3 compatibility.

## Status and ownership

- **PR 3 (this harness):** version-pinned topology, disposable credentials,
  isolated prefix/bucket conventions, start/stop instructions and deterministic
  cleanup. Running it without a production adapter reports **SKIP**.
- **PR 13 (production adapter):** the production S3-compatible adapter, real
  `put`/`head`/`get`, exact ranged reads, timeout/corruption handling, remote
  cold reader bootstrap and mandatory real RustFS integration/CI evidence.

A fake-object-store test is **not** RustFS conformance. Do not label a
scaffold-only run as a passing RustFS integration test.

## Pinned image

| Field | Value |
|---|---|
| Image | `rustfs/rustfs:1.0.7` |
| Digest | `sha256:69bd3c4d8d79b74723bfd68c9fbd9085155d4d4b44a5a136d87502f3075cc68c` |
| Verified | [Upstream 1.0.7 Docker image publishing job](https://github.com/rustfs/rustfs/actions/runs/45815256538/job/139893350710), 2026-11-26 |
| S3 API | `http://127.0.0.1:9000` |
| Console | `http://127.0.0.1:9001` |

Update the tag/digest only as an explicit, reviewed change. Rust's
provider-neutral `ObjectStore` contract deliberately assumes **no** provider
guarantee (conditional writes, listing consistency, read-after-write) until the
production adapter measures it.

`PRE-D04-B-RUSTFS` upgrades the reference provider from 1.0.1 to 1.0.7.
The [1.0.7 condition-key implementation](https://github.com/rustfs/rustfs/blob/1.0.7/crates/policy/src/policy/function/key_name.rs)
recognizes `s3:if-none-match` and `s3:if-match`. The earlier 1.0.1
allowlist lacked these keys. The source change and verified image digest
are not proof of policy enforcement in Quervant's fixture. Before merging
this upgrade, rerun D04-A and the existing RustFS regressions and exercise
real conditional-write authorization with a non-administrative principal.
D04-B retains responsibility for the complete approved credential boundary.
No architecture, Codegrinder roadmap or workflow-state change is implied.

Previously recorded benchmark and acceptance results retain their original
provider identities. New acceptance is against the 1.0.7 image above.

## D04 fail-closed acceptance runner

`run-d04.sh` is the mandatory real-provider D04 entry point. It is not a
startup-only scaffold and it never treats missing infrastructure as SKIP:

```sh
# Complete D04 acceptance: D04-A conditional updates plus D04-B credentials.
bash tests/rustfs/run-d04.sh

# Focused D04-B development run (R1 only) with the same service setup.
bash tests/rustfs/run-d04.sh --credential-smoke

# Focused D04-B IAM and bypass boundaries (R6 then R7, exact tests).
bash tests/rustfs/run-d04.sh --credential-boundary-smoke
```

It preserves the five-variable all-or-none `QUERVANT_RUSTFS_*` external-service
contract, starts the digest-pinned compose fixture in a unique owned project
when no external service is supplied, requires both `/health` and an
authenticated S3 request before running tests (RustFS can report liveness
before storage/IAM quorum is ready), runs each Cargo target serially, propagates
either exit status and removes only its own project/volume. The owned fixture's
root secret is a fresh 256-bit value from Python's `secrets` module, passed only
through the environment; both Compose startup streams are discarded so a failed
startup reports only a fixed credential-free error. Missing infrastructure or a
failed test is still a non-zero failure.

D04-B's `d04_credentials_rustfs` target provisions one disposable bucket, a
second owned probe bucket, three unique application IAM users and three uniquely named
identity policies (Publication Authority, Writer, Reader) through the
`/rustfs/admin/v3` API. Fixture names and identities and the three IAM secrets
are fresh OS-random 128-bit draws; the scratch directory is created owner-only
at creation and request files use `create_new` mode `0600`. Policies are
explicit `Allow` only and grant exactly the canonical fixture authority/data
prefixes: Authority conditionally creates/CASes `authority/CURRENT` and
create-only writes intent/history; Writer create-only writes
manifests/segments/state; Reader reads CURRENT and data. No policy grants
`ListBucket`, deletion, copy, version, tagging, ACL, bucket policy, IAM, STS or
admin actions. Every permitted write requires an absent `x-amz-copy-source` and
the create-only `If-None-Match` condition (Authority may also use exact-token
`If-Match` on CURRENT). R6 additionally creates one detached enabled user and
one single-action control policy as eligible deletion targets; root removes
both after direct scoped denials and verifies their absence. The suite removes
only owned users, policies and buckets. Root credentials are fixture-only.

Negative probes use signed raw S3 requests so a cooperative
adapter cannot hide a provider-policy defect. Ordinary raw requests use
`curl --aws-sigv4`; the literal `../` traversal request uses the vetted
`aws-sigv4` signer with curl `path-as-is` and a root signed-transport control.
Allowed operations use the
production adapters. The probes include Authority CopyObject to absent CURRENT
and intent/history, Writer/Reader strict creation of absent metadata, full-key
batch deletion, multipart stale/unconditional completion for metadata and
CURRENT, raw Authority `If-Match: *` replacement plus quoted-wildcard, empty,
weak, unquoted, comma-separated and internally quoted condition variants, and
encoded/traversal paths built from the full canonical segment filename. R7 also
checks `UploadPartCopy` with the exact readable source and a checked root
request-shape control. A root `200` with a parsed `CopyPartResult` ETag requires
direct `403 AccessDenied` on Writer segment, Authority intent and Authority
exact-token CURRENT copy-part requests; definitive root `501 NotImplemented`
records only an unavailable route on the pinned provider. The Writer batch delete must be
answered with HTTP 200 and exactly one parsed per-key `AccessDenied` naming the
exact full key with no `Deleted` entry; a root-only one-key control on a separate
disposable key returns HTTP 200 with that key in `Deleted` and root `NoSuchKey`.
Every successfully initiated multipart upload is registered in a test-only
root-abort guard immediately after initiation; normal paths require a checked
200/204 abort, and unwinding makes one bounded best-effort attempt without
claiming success. Direct authorization denials and the separately permitted fail-closed
responses are followed by independent root re-reads of exact bytes/ETag;
attempted creations are proven absent. Response bodies and
headers are capped at 1 MiB by curl and by the reading helper; a missing or
over-limit response is a transport error, never a provider denial. See
[`docs/TESTING.md`](../../docs/TESTING.md) for R1–R7 and the invariant mapping.
This is fixture evidence for the pinned single-instance provider only; D04-C/F/G/I
and D14 retain production key, grant/publication, credential and destructive-GC
ownership.

Pinned-provider qualification: RustFS 1.0.7 implements standard HTTP
`If-Match: *` semantics (the wildcard matches an existing representation). The
Authority CURRENT replacement statement uses IAM string operators to admit the
shape of one quoted nonempty tag; the provider's conditional write enforces
equality to the current ETag. R1 requires the primary scoped raw wildcard PUT
to return direct `403 AccessDenied` with unchanged root-observed bytes/ETag,
paired with a final root wildcard PUT of the same request shape returning `200`
and replacing that present key with new bytes/ETag. Quoted lone star, empty,
weak, unquoted and both comma-list raw PUT forms require direct `403`. An
internally quoted malformed raw PUT permits definite `400` syntax rejection or
`403`; wildcard multipart initiation permits `400`, `403` or `412`, or guarded
initiation followed by denied completion. Wildcard completion from a valid-token
upload requires direct `403`; comma-list completion permits `400` or `403`.
Those permitted branches are fail-closed evidence, not observed IAM denials.
The prior full runner passed six D04-A and seven D04-B real tests (R1–R7),
including R6 eligible detached-user/policy deletion and attachment denials and
R7 bypass probes; it preceded the stricter wildcard oracle and root control.
When R7's root copy-part control returns a valid `200 CopyPartResult`, the
test requires direct `403 AccessDenied` for Writer segment, Authority intent
and Authority exact-token CURRENT copy-part requests,
followed by checked aborts and root state checks; its separate definitive
`501 NotImplemented` branch establishes only route unavailability. Root copy-part
success alone is not scoped authorization evidence. An earlier R7 run recorded
root literal traversal as `400 InvalidArgument` / `Invalid object key`, a
provider key-path rejection rather than IAM proof. The passing R7 test accepts
the scoped literal PUT only on direct `403 AccessDenied` or the same definitive
path rejection, and independently confirms unchanged canonical segment bytes
and ETag; the passing runner output does not identify which scoped branch
occurred. Generic non-2xx responses, signature failures and transport errors
are not authorization evidence. Duplicate `If-Match` fields were rejected with
HTTP 403 `SignatureDoesNotMatch` before IAM evaluation, so that duplicate probe
is fail-closed evidence only and is not counted as IAM proof. HTTP wildcard
semantics remain in the provider but are excluded by the scoped policy for the
single-instance fixture; this is not multi-node, production-credential or remote
GC qualification.

## Running

```sh
# Without a production adapter (PR 3): prints SKIP and exits 0.
tests/rustfs/run.sh

# With a production adapter (PR 13 and later):
QUERVANT_PRODUCTION_S3_ADAPTER=1 tests/rustfs/run.sh
```

Environment variables:

| Variable | Purpose | Default |
|---|---|---|
| `QUERVANT_PRODUCTION_S3_ADAPTER` | `1` enables real adapter tests | `0` (SKIP) |
| `RUSTFS_PORT` | S3 API port | `9000` |
| `RUSTFS_CONSOLE_PORT` | console port | `9001` |
| `RUSTFS_ACCESS_KEY` / `RUSTFS_SECRET_KEY` | disposable test credentials | test-only defaults |
| `RUSTFS_COMPOSE_PROJECT` | compose project / name prefix | `quervant-rustfs-pr3` |

The script registers a `trap` that runs `compose down -v --remove-orphans`, so
the container and its volume are removed even on failure.

## Isolation and cleanup

- Always use a unique bucket/prefix per run (for example
  `quervant-<pr>-<random>`); never reuse committed object keys.
- Credentials are disposable and scoped to the ephemeral local volume only.
- Do **not** point the harness at a shared bucket or long-lived credentials.

## Requirements

- `podman` or `docker` with a compose provider.
- Reachable image registry for the first pull (the image is then cached).
- Network access to `127.0.0.1:9000` / `127.0.0.1:9001`.

If the container runtime or image is unavailable, the harness cannot start;
record **BLOCKED — ENVIRONMENT**, not PASS. PR 3 does not make container startup
a completion gate.
