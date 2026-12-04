# PERF-07-H evidence archive

`perf07h-evidence.tar.gz` contains the source-qualified local runner receipts
(`local/`, one directory per gate label) and the terminal RustFS session receipts
(`remote/rustfs-terminal-*`). Every member is a regular file with a safe relative
path. `members.txt` is the exact member list, `members.sha256` is the
member-checksum manifest using the names stored in the tar, and `SHA256SUMS`
covers the archive itself.

Historical archive: extracted into a fresh empty directory and every member
verified with `sha256sum -c members.sha256` (301/301 OK).

Reviewer-fix archive: `review-fix-db24d6cd2d43.tar.gz`
(`589cd6dcc806abcef4f4f35579293001d0891ef2553ca40756d42077c920abe7`) with
`review-fix-db24d6cd2d43-members.sha256`; 347 regular members, fresh extraction
verified 347/347. It contains the focused, terminal and terminal-RustFS receipts,
gate status, readiness/provenance, markers and cleanup proof for TESTED
`db24d6cd2d43cc12500c6ab7a11af9bca194e9be`. `SHA256SUMS` retains the historical
entry and adds the new archive entry. The historical archive and member lists
were not modified.
