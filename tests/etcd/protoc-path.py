#!/usr/bin/env python3
"""Resolve the pinned vendored `protoc` executable for Distributed builds (D02 §9.2).

Upstream `etcd-client`'s build script needs `PROTOC` exported *before* Cargo
invokes it; a value set inside Quervant's own `build.rs` cannot propagate. This
script reproduces the pinned `protoc-bin-vendored` host selection from Cargo's
resolved metadata and prints exactly one absolute path on success.

It never downloads anything, never touches the Cargo registry, never falls back
to a system `protoc`, and never guesses an unsupported host. All diagnostics go
to stderr; a failure exits non-zero.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path

PINNED_VERSION = "3.2.0"
EXPECTED_BANNER = "libprotoc 31.1"

# Exact finite host-prefix -> pinned vendor package suffix map. The Linux
# x86_64 entry is the mandatory local/hosted qualification platform.
HOST_MAP: tuple[tuple[str, str], ...] = (
    ("x86_64", "linux-x86_64"),
)


def repo_root() -> Path:
    return Path(__file__).resolve().parents[2]


def fail(message: str) -> "NoReturn":  # type: ignore[name-defined]
    print(f"protoc-path: {message}", file=sys.stderr)
    raise SystemExit(1)


def select_suffix(host: str) -> str:
    """Map an exact `rustc` host triple to a pinned vendor package suffix."""
    if host.endswith("-linux-gnu") or "-linux-" in host:
        arch = host.split("-", 1)[0]
        mapping = {
            "x86_64": "linux-x86_64",
            "i686": "linux-x86_32",
            "i586": "linux-x86_32",
            "aarch64": "linux-aarch_64",
            "powerpc64le": "linux-ppcle_64",
            "s390x": "linux-s390_64",
        }
        suffix = mapping.get(arch)
        if suffix is None:
            fail(f"unsupported linux host triple {host!r}")
        return suffix
    if host == "x86_64-apple-darwin":
        return "macos-x86_64"
    if host == "aarch64-apple-darwin":
        return "macos-aarch_64"
    if host.startswith("x86_64-") and host.endswith("-windows-msvc"):
        return "win32"
    if host.startswith("i686-") and host.endswith("-windows-msvc"):
        return "win32"
    fail(f"unsupported host triple {host!r}")


def host_triple() -> str:
    try:
        proc = subprocess.run(
            ["rustc", "-vV"],
            check=True,
            capture_output=True,
            text=True,
            timeout=60,
        )
    except (OSError, subprocess.SubprocessError) as exc:
        fail(f"cannot run rustc: {exc.__class__.__name__}")
    for line in proc.stdout.splitlines():
        if line.startswith("host:"):
            return line.split(":", 1)[1].strip()
    fail("rustc -vV did not report a host triple")


def package_bin(package: str) -> Path:
    try:
        proc = subprocess.run(
            ["cargo", "metadata", "--locked", "--format-version", "1"],
            check=True,
            capture_output=True,
            text=True,
            timeout=120,
            cwd=repo_root(),
        )
    except (OSError, subprocess.SubprocessError) as exc:
        fail(f"cargo metadata failed: {exc.__class__.__name__}")
    try:
        metadata = json.loads(proc.stdout)
    except json.JSONDecodeError:
        fail("cargo metadata output is not JSON")

    matches = [
        entry
        for entry in metadata.get("packages", [])
        if entry.get("name") == package and entry.get("version") == PINNED_VERSION
    ]
    if len(matches) != 1:
        fail(f"expected exactly one {package}=={PINNED_VERSION}, found {len(matches)}")
    entry = matches[0]
    source = entry.get("source") or ""
    if "registry+" not in source:
        fail(f"{package} is not a registry package ({source!r})")
    manifest = Path(entry["manifest_path"]).resolve()
    exe = "protoc.exe" if sys.platform == "win32" else "protoc"
    return manifest.parent / "bin" / exe


def main() -> int:
    host = host_triple()
    suffix = select_suffix(host)
    candidate = package_bin(f"protoc-bin-vendored-{suffix}")
    if not candidate.is_file():
        fail(f"missing pinned protoc at {candidate}")
    if any(ch in str(candidate) for ch in "\n\r\t"):
        fail("protoc path contains a control character")
    if os.name != "nt" and not os.access(candidate, os.X_OK):
        fail(f"pinned protoc is not executable: {candidate}")
    resolved = candidate.resolve()

    try:
        proc = subprocess.run(
            [str(resolved), "--version"],
            check=True,
            capture_output=True,
            text=True,
            timeout=60,
        )
    except (OSError, subprocess.SubprocessError) as exc:
        fail(f"pinned protoc did not run: {exc.__class__.__name__}")
    banner = proc.stdout.strip()
    if banner != EXPECTED_BANNER:
        fail(f"unexpected protoc banner {banner!r} (expected {EXPECTED_BANNER!r})")

    print(resolved)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
