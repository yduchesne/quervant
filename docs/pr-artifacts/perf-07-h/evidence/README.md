# PERF-07-H evidence archive

`perf07h-evidence.tar.gz` contains the source-qualified local runner receipts
(`local/`, one directory per gate label) and the terminal RustFS session receipts
(`remote/rustfs-terminal-*`). Every member is a regular file with a safe relative
path. `members.txt` is the exact member list, `members.sha256` is the
member-checksum manifest using the names stored in the tar, and `SHA256SUMS`
covers the archive itself.

Historical archive: extracted into a fresh empty directory and every member
verified with `sha256sum -c members.sha256` (301/301 OK).

The reviewer-fix archive `review-fix-db24d6cd2d43.tar.gz` contains 347 regular files for TESTED
`db24d6cd2d43cc12500c6ab7a11af9bca194e9be`. Fresh extraction verified all 347
members. The SHA-256 of `review-fix-db24d6cd2d43-members.sha256` is
`1d6d3efcdd137e8393c4e9d18b1dc9aa82c7b5f53a675b0b5336a9a5ec803656`.
`SHA256SUMS` covers both archives and the reviewer-fix member manifest.

In the reviewer-fix archive, `readiness.md` records the tested identity and
final disposition. The timestamps in `focused-001/RF-LIST/end.utc` and
`terminal-001/QA01/start.utc` establish the order of the two campaigns.
A contemporaneous `READY_LOCAL` decision is missing from the retained evidence.
