#!/usr/bin/env python3
"""Single-toolchain policy guard for the Quervant repository.

This checker is deliberately narrow and dependency-free (Python standard
library only). It proves the current engineering boundary:

* ``rust-toolchain.toml`` selects exactly one release plus the required
  components, with no floating alias;
* no tracked first-party Cargo manifest declares a minimum-version field;
* ``install.sh`` pins the same release for Cargo developer tools;
* the ordinary ``rustc``/``cargo`` on ``PATH`` are that exact release.

It never installs, selects or launches a second compiler.
"""

from __future__ import annotations

import os
import re
import subprocess
import sys
import tomllib
from pathlib import Path

PIN_FILENAME = "rust-toolchain.toml"
PIN_SECTION = "toolchain"
PIN_KEYS = {"channel", "profile", "components"}
PIN_PROFILE = "minimal"
PIN_COMPONENTS = ["rustfmt", "clippy", "llvm-tools-preview"]
PIN_RELEASE_RE = re.compile(r"[0-9]+\.[0-9]+\.[0-9]+")

# The owned workspace manifests that must always be present and pinned free.
WORKSPACE_MANIFESTS = (
    "Cargo.toml",
    "crates/quervant-core/Cargo.toml",
    "crates/quervant-objectstore/Cargo.toml",
    "crates/quervant-distributed/Cargo.toml",
)

INSTALLER_FILENAME = "install.sh"
INSTALLER_PIN_RE = re.compile(r"(?m)^readonly PROJECT_RUST_TOOLCHAIN=(\S+)$")

VERSION_FLAG = "--version"


class PolicyError(Exception):
    """A deterministic, user-facing toolchain policy violation."""


def repo_root() -> Path:
    """Return the repository root for this checker file."""

    return Path(__file__).resolve().parents[2]


def _read_text(path: Path, label: str) -> str:
    try:
        return path.read_text(encoding="utf-8")
    except FileNotFoundError:
        raise PolicyError(f"{label}: file is missing") from None
    except IsADirectoryError:
        raise PolicyError(f"{label}: path is a directory, not a file") from None
    except OSError as exc:
        raise PolicyError(f"{label}: unreadable ({exc.strerror or exc})") from None
    except UnicodeDecodeError as exc:
        raise PolicyError(f"{label}: not valid UTF-8 ({exc.reason})") from None


def _parse_toml(path: Path, label: str) -> dict:
    text = _read_text(path, label)
    try:
        return tomllib.loads(text)
    except tomllib.TOMLDecodeError as exc:
        raise PolicyError(f"{label}: invalid TOML ({exc})") from None


def read_pin(root: Path) -> str:
    """Return the pinned release after validating ``rust-toolchain.toml``."""

    data = _parse_toml(root / PIN_FILENAME, PIN_FILENAME)
    if set(data) != {PIN_SECTION}:
        raise PolicyError(
            f"{PIN_FILENAME}: only a [{PIN_SECTION}] table is allowed, "
            f"found top-level {sorted(data)}"
        )
    toolchain = data[PIN_SECTION]
    if not isinstance(toolchain, dict):
        raise PolicyError(f"{PIN_FILENAME}: [{PIN_SECTION}] must be a table")
    if set(toolchain) != PIN_KEYS:
        raise PolicyError(
            f"{PIN_FILENAME}: [{PIN_SECTION}] must declare exactly "
            f"{sorted(PIN_KEYS)}, found {sorted(toolchain)}"
        )

    channel = toolchain["channel"]
    if not isinstance(channel, str) or PIN_RELEASE_RE.fullmatch(channel) is None:
        raise PolicyError(
            f"{PIN_FILENAME}: channel must be an exact release token such as "
            f"1.98.1 (no alias, channel name or suffix), found {channel!r}"
        )

    profile = toolchain["profile"]
    if profile != PIN_PROFILE:
        raise PolicyError(
            f"{PIN_FILENAME}: profile must be {PIN_PROFILE!r}, found {profile!r}"
        )

    components = toolchain["components"]
    if components != PIN_COMPONENTS:
        raise PolicyError(
            f"{PIN_FILENAME}: components must be exactly {PIN_COMPONENTS}, "
            f"found {components!r}"
        )
    return channel


def validate_installer_pin(root: Path, pin: str) -> None:
    """Require one ``readonly PROJECT_RUST_TOOLCHAIN`` literal equal to ``pin``."""

    text = _read_text(root / INSTALLER_FILENAME, INSTALLER_FILENAME)
    matches = INSTALLER_PIN_RE.findall(text)
    if len(matches) != 1:
        raise PolicyError(
            f"{INSTALLER_FILENAME}: expected exactly one "
            f"'readonly PROJECT_RUST_TOOLCHAIN=<release>' declaration, found {len(matches)}"
        )
    if matches[0] != pin:
        raise PolicyError(
            f"{INSTALLER_FILENAME}: PROJECT_RUST_TOOLCHAIN is {matches[0]!r} but "
            f"{PIN_FILENAME} pins {pin!r}"
        )


def unique_paths(paths: list[str]) -> list[str]:
    """Return ``paths`` de-duplicated in first-seen order, dropping empties."""

    seen: dict[str, None] = {}
    for path in paths:
        if path:
            seen.setdefault(path, None)
    return list(seen)


def validate_manifests(root: Path, paths: list[str]) -> None:
    """Reject any owned manifest that declares a minimum-version field."""

    unique = unique_paths(paths)
    if not unique:
        raise PolicyError("no tracked Cargo manifests were found")
    for required in WORKSPACE_MANIFESTS:
        if required not in unique:
            raise PolicyError(f"{required}: owned workspace manifest is not tracked")

    for path in unique:
        data = _parse_toml(root / path, path)
        package = data.get("package")
        if package is not None and not isinstance(package, dict):
            raise PolicyError(f"{path}: [package] must be a table")
        workspace = data.get("workspace")
        workspace_package = None
        if isinstance(workspace, dict):
            candidate = workspace.get("package")
            if candidate is not None and not isinstance(candidate, dict):
                raise PolicyError(f"{path}: [workspace.package] must be a table")
            workspace_package = candidate
        for section, name in ((package, "package"), (workspace_package, "workspace.package")):
            if isinstance(section, dict) and "rust-version" in section:
                raise PolicyError(
                    f"{path}: [{name}] must not declare rust-version; this repository "
                    "supports exactly one pinned toolchain and no minimum-version policy"
                )


def _validate_version_output(tool: str, pin: str, output: str) -> None:
    lines = (output or "").splitlines()
    tokens = lines[0].split() if lines else []
    if len(tokens) < 2:
        raise PolicyError(f"{tool} {VERSION_FLAG}: no usable version line in {output!r}")
    if tokens[0] != tool:
        raise PolicyError(
            f"{tool} {VERSION_FLAG}: first token is {tokens[0]!r}, expected {tool!r}"
        )
    if tokens[1] != pin:
        raise PolicyError(
            f"{tool} {VERSION_FLAG}: reported {tokens[1]!r}; this repository "
            f"supports only Rust {pin}"
        )


def validate_versions(pin: str, rustc_output: str, cargo_output: str) -> None:
    """Require exact release-token matches for both compilers."""

    _validate_version_output("rustc", pin, rustc_output)
    _validate_version_output("cargo", pin, cargo_output)


def tracked_manifests(root: Path) -> list[str]:
    """Return every tracked Cargo manifest path, decoded and de-duplicated."""

    try:
        completed = subprocess.run(
            ["git", "ls-files", "-z", "--", "Cargo.toml", ":(glob)**/Cargo.toml"],
            cwd=root,
            check=True,
            capture_output=True,
        )
    except FileNotFoundError:
        raise PolicyError("git: executable not found") from None
    except subprocess.CalledProcessError as exc:
        detail = (exc.stderr or b"").decode("utf-8", "replace").strip()
        raise PolicyError(f"git ls-files: exited {exc.returncode}: {detail}") from None
    return unique_paths([os.fsdecode(raw) for raw in completed.stdout.split(b"\0")])


def _tool_version(root: Path, tool: str) -> str:
    try:
        completed = subprocess.run(
            [tool, VERSION_FLAG], cwd=root, check=True, capture_output=True
        )
    except FileNotFoundError:
        raise PolicyError(f"{tool}: executable not found on PATH") from None
    except subprocess.CalledProcessError as exc:
        detail = (exc.stderr or b"").decode("utf-8", "replace").strip()
        raise PolicyError(f"{tool} {VERSION_FLAG}: exited {exc.returncode}: {detail}") from None
    return completed.stdout.decode("utf-8", "replace")


def main() -> int:
    root = repo_root()
    try:
        pin = read_pin(root)
        manifests = tracked_manifests(root)
        validate_manifests(root, manifests)
        validate_installer_pin(root, pin)
        validate_versions(pin, _tool_version(root, "rustc"), _tool_version(root, "cargo"))
    except PolicyError as exc:
        print(f"QUERVANT_TOOLCHAIN_POLICY_FAIL: {exc}", file=sys.stderr)
        return 1
    print(f"QUERVANT_TOOLCHAIN_POLICY_PASS version={pin} manifests={len(manifests)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
