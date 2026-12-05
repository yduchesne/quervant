# D01 dependency audit

Implementation SHA: `9ede2e807747e2adff43db73d1800330ea3f19f3`.

## Resolution

`cargo metadata --format-version 1 --manifest-path crates/quervant-distributed/Cargo.toml`
(without `--locked`, the single authorised resolution step) produced the root
`Cargo.lock` delta. All later commands used `--locked`.

| Measure | Result |
|---|---|
| Baseline package records | 221 |
| Records after resolution | 303 |
| Added records | 82 |
| Removed records | 0 |
| Changed version/source/checksum | 0 |
| Pre-existing records byte-identical (`name,version,source,checksum`) | yes (script-verified) |

Every pre-existing package dependency-list change is explainable as (a) feature-driven
edge activation from the new transport features or (b) textual version/source
disambiguation of an already-resolved edge:

- `quervant-distributed` gains its declared direct dependencies.
- `tokio` gains `signal-hook-registry`; `tokio-util` gains `futures-util`; `tower` gains
  the tonic-required feature deps; `hyper` gains `httpdate`; `time` gains `itoa`.
- `base64` → `base64 0.23.1`, `windows-sys` → `windows-sys 0.61.2`,
  `getrandom` → `getrandom 0.3.4`, `synstructure` → `synstructure 0.14.0`: the same
  resolved packages, now unambiguously named because a second version of each exists.

No `cargo update` was run and no lock entry was hand-edited. Standalone adapter
lockfiles are unchanged. Per §3.2/D05, this is a legitimate additive delta; the hosted
router may still classify `FULL` and that is accepted (see `decisions.md`, D05/D14).

## Direct dependency additions (exact pins)

`tokio =1.53.3`, `tokio-util =0.7.20`, `futures =0.3.34`, `bytes =1.12.1`,
`sha2 =0.11.0`, `tracing =0.1.44`, `tonic =0.14.9` (`transport,router,codegen,tls-ring`,
no default features), `tonic-prost =0.14.9`, `prost =0.14.4`;
build: `tonic-prost-build =0.14.9`, `protoc-bin-vendored =3.2.0`;
dev: `tokio` (`test-util,process,io-util`), `rcgen =0.14.10` (`crypto,pem,ring`),
`tempfile =3.27.0`.

No `async-trait`, `serde`, CLI, OpenSSL, alternate TLS backend or system `protoc` was
added. `async-trait` is transitive via Tonic's `codegen` feature (used by generated code).

## License review of the 82 added records

| License expression | Records |
|---|---:|
| `MIT OR Apache-2.0` | 42 |
| `MIT` | 21 |
| `Apache-2.0` | 6 |
| `MIT/Apache-2.0` | 3 |
| `Apache-2.0 OR MIT` | 3 |
| `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` | 2 |
| `ISC` | 2 |
| `Apache-2.0 AND ISC` | 1 |
| `Apache-2.0 OR ISC OR MIT` | 1 |
| `MIT AND BSD-3-Clause` | 1 |

All are permissive and compatible with the crate's Elastic-2.0 licence and the
Apache-2.0 core/objectstore licences. No copyleft-only dependency was introduced.

## Vendored protoc provenance

| Item | Value |
|---|---|
| Crate | `protoc-bin-vendored-linux-x86_64 3.2.0` (MIT), fetched by Cargo from crates.io |
| Resolved binary | `~/.cargo/registry/src/<index>/protoc-bin-vendored-linux-x86_64-3.2.0/bin/protoc` |
| Actual version | `libprotoc 31.1` |
| Selection | `protoc_bin_vendored::protoc_bin_path()` inside `build.rs`; never the user `PATH`, never a network fetch |
| Lock record | present in the root `Cargo.lock` with the crates.io checksum |

Ring requires the host C toolchain that was recorded in `preflight.md` (`cc 13.3.0`);
no additional installation was needed.

## RustSec advisory review

`cargo audit` is **not installed** and the repository has no other approved audit
mechanism, so the advisory database was fetched read-only
(`rustsec/advisory-db` `main` at commit `7720381ba9643c278c87f0a39c94c5e129d1522d`,
2026-12-04T23:15:37Z) and every non-withdrawn advisory whose package name matches a
resolved package was evaluated against the resolved version (1571 advisories, 27
package-name matches, 72 patched/unaffected hits).

Findings:

| Advisory | Package@resolved | Classification |
|---|---|---|
| `RUSTSEC-2026-0009` | `time 0.3.45` | Denial of service via `time::Date::parse`/`Rfc2822` parsing. **Pre-existing baseline version**, brought in by `criterion`/`rcgen`; D01 never calls that parsing API (`rcgen` uses `date_time_ymd`). Not introduced by D01. |
| `RUSTSEC-2026-0592` | `url 2.5.8` | Stack overflow via `url::Url::origin`. **Pre-existing baseline version** (AWS SDK objectstore path). Not introduced by D01 and not on any D01 code path. |

Informational (not vulnerabilities) records for unmaintained/unsound crates in the graph
include `ring 0.17.14` (unmaintained advisory), `pin-utils 0.1.1` (unmaintained) and
several `unsound` informational advisories for APIs D01 does not use.

**No D01-added package is listed as affected by a non-informational advisory.**

Remediation of the two pre-existing advisories requires changing existing resolved
versions, which §3.2/D04 forbids in this work package (`cargo update` is not
authorised). They are recorded as a maintenance follow-up, not as a D01 regression.
