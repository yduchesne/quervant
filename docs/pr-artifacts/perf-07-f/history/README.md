# PERF-07-F historical evidence and reports

This directory preserves the published artifact bytes from repository commit
`0a05d7ee4b2c0dd69577e2623a2ace898dafc66c`. The archive contains the five previous current reports
(README, implementation report, continuation checklist, command table, decision
register) and all eleven files previously under `evidence/`.

- [Historical archive](historical-0a05d7e.tar.gz)
- [Archive checksum](SHA256SUMS)
- [Original member checksums](members.sha256)
- [Preservation receipt](preservation-receipt.txt)

## Evidence classification

These files are **historical summaries and output excerpts**. They retain the
original claims, old candidate identities, stale status language, and missing
receipt fields without correction inside the archive. They do not qualify the
current repaired source.

The original coverage files contain argv, an exit assertion, and percentages,
rather than complete coverage output and provenance. The original combined
RustFS file summarizes gate counts, one absence assertion, and session status;
it does not include the full per-gate source checks, topology, child/logger exit
receipts, or runtime-backed cleanup proof. Other published logs omit some or all
source/time/exit fields. The old reports also disagree about the current source
identity and completion state.

**Integrity is not qualification.** The checksum files and preservation receipt
prove which bytes were preserved. They do not establish that a test ran against
the required source, passed the required environment, or met the complete
acceptance contract. Recover complete original receipts before considering any
historical gate reusable, and prove equivalent inputs. New assertions require
current verification even if an earlier result was valid for its own source.

## Preservation procedure

The archive uses sorted member paths, fixed ownership/mode/time metadata and a
gzip header with no filename and a zero timestamp. Two independent builds were
byte-equal. Every member was compared with `git show 0a05d7ee4b2c0dd69577e2623a2ace898dafc66c:<path>`,
then extracted into a temporary directory and compared byte-for-byte with the
original working file **before** the old current-evidence copies were removed.
The [member manifest](members.sha256) lists all 16 preserved paths.

From this directory, `sha256sum --check SHA256SUMS` verifies the archive. Extract
into a separate task-owned directory and use `members.sha256` there to verify
the original members. The current report is
[implementation-and-verification.md](../implementation-and-verification.md).
