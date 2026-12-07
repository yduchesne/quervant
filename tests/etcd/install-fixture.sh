#!/usr/bin/env bash
# Install the pinned official etcd v3.6.17 release into an owned directory.
# No Docker, no system install, no mirrors, no floating versions.
#
# Usage: tests/etcd/install-fixture.sh <owned-empty-absolute-destination>
set -euo pipefail

VERSION="3.6.17"
ARCHIVE="etcd-v${VERSION}-linux-amd64.tar.gz"
URL="https://github.com/etcd-io/etcd/releases/download/v${VERSION}/${ARCHIVE}"
SHA256="5c6365e03d0c81f605458f3f9a115f6daaebca08d1fb42d3ab0f1a38fd30909c"
SIZE="25282039"
DIRNAME="etcd-v${VERSION}-linux-amd64"

fail() {
  printf 'install-fixture: %s\n' "$1" >&2
  exit 1
}

[ "$#" -eq 1 ] || fail "expected exactly one destination argument"

dest="$1"
case "$dest" in
  /*) ;;
  *) fail "destination must be an absolute path" ;;
esac

[ "$(uname -s)" = "Linux" ] || fail "only Linux x86_64 is qualified"
[ "$(uname -m)" = "x86_64" ] || fail "only Linux x86_64 is qualified"

for tool in curl sha256sum tar stat id ls; do
  command -v "$tool" >/dev/null 2>&1 || fail "missing required tool: $tool"
done

# The caller must pre-create an owned, empty, regular destination directory.
[ -d "$dest" ] || fail "destination must be a pre-created directory"
[ ! -L "$dest" ] || fail "destination must not be a symlink"
[ "$(stat -c %u "$dest")" = "$(id -u)" ] || fail "destination must be owned by the current user"
[ -z "$(ls -A "$dest")" ] || fail "destination must be empty"

archive="$dest/$ARCHIVE"

curl --fail --location --proto '=https' \
  --connect-timeout 10 --max-time 120 \
  --output "$archive" "$URL" || fail "download failed"

actual_size="$(stat -c %s "$archive")"
[ "$actual_size" = "$SIZE" ] || fail "size mismatch: $actual_size != $SIZE"

printf '%s  %s\n' "$SHA256" "$archive" | sha256sum --check --strict --status \
  || fail "sha256 mismatch"

tar -xzf "$archive" -C "$dest" "$DIRNAME/etcd" "$DIRNAME/etcdctl" \
  || fail "extraction failed"

etcd_bin="$dest/$DIRNAME/etcd"
etcdctl_bin="$dest/$DIRNAME/etcdctl"
for bin in "$etcd_bin" "$etcdctl_bin"; do
  [ -f "$bin" ] && [ ! -L "$bin" ] || fail "missing regular file: $bin"
  [ -x "$bin" ] || fail "not executable: $bin"
done

# Capture complete output and check the producer's exit status before matching.
# With pipefail, piping a version command to grep -q can report SIGPIPE even
# when the expected first line matches (etcdctl prints its API version next).
etcd_version_output="$("$etcd_bin" --version)" || fail "etcd version command failed"
grep -Fxq "etcd Version: ${VERSION}" <<< "$etcd_version_output" \
  || fail "unexpected etcd version"
etcdctl_version_output="$("$etcdctl_bin" version)" || fail "etcdctl version command failed"
grep -Fxq "etcdctl version: ${VERSION}" <<< "$etcdctl_version_output" \
  || fail "unexpected etcdctl version"

printf 'etcd_bin=%s\n' "$etcd_bin"
printf 'etcdctl_bin=%s\n' "$etcdctl_bin"
printf 'archive_sha256=%s\n' "$SHA256"
