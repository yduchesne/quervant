# PERF-07-H evidence archive

`perf07h-evidence.tar.gz` contains the source-qualified local runner receipts
(`local/`, one directory per gate label) and the terminal RustFS session receipts
(`remote/rustfs-terminal-*`). Every member is a regular file with a safe relative
path. `members.txt` is the exact member list, `members.sha256` is the
member-checksum manifest using the names stored in the tar, and `SHA256SUMS`
covers the archive itself.

The archive was extracted into a fresh empty directory and every member was
verified with `sha256sum -c members.sha256` (301/301 OK). The retained QA10 receipt shows a passing run. The reported earlier failure and cleanup have no separate receipts in this archive.
