#!/usr/bin/env python3
"""Deterministic tests for the single-toolchain policy guard.

Only pure string/TOML fixtures are used: no external process runs a second
compiler, and no real toolchain state is modified.
"""

from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

import check_policy

PIN_TOML = """\
[toolchain]
channel = "1.98.1"
profile = "minimal"
components = ["rustfmt", "clippy", "llvm-tools-preview"]
"""

ROOT_MANIFEST = """\
[workspace]
resolver = "3"
members = ["crates/quervant-core", "crates/quervant-objectstore", "crates/quervant-distributed"]

[workspace.package]
edition = "2024"
repository = "https://github.com/yduchesne/quervant"
"""

MEMBER_MANIFEST = """\
[package]
name = "{name}"
version = "0.1.0"
edition.workspace = true
license = "Apache-2.0"
"""


def _workspace_paths() -> list[str]:
    return list(check_policy.WORKSPACE_MANIFESTS)


class PolicyFixture:
    """A throwaway repository root with the mandatory workspace manifests."""

    def __init__(self, pin: str = PIN_TOML, root_manifest: str = ROOT_MANIFEST) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)
        (self.root / "rust-toolchain.toml").write_text(pin, encoding="utf-8")
        (self.root / "Cargo.toml").write_text(root_manifest, encoding="utf-8")
        for path in _workspace_paths()[1:]:
            target = self.root / path
            target.parent.mkdir(parents=True, exist_ok=True)
            name = path.split("/")[1]
            target.write_text(MEMBER_MANIFEST.format(name=name), encoding="utf-8")

    def write(self, path: str, text: str) -> str:
        target = self.root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text, encoding="utf-8")
        return path

    def cleanup(self) -> None:
        self._tmp.cleanup()


class PinTests(unittest.TestCase):
    def setUp(self) -> None:
        self.fixture = PolicyFixture()
        self.addCleanup(self.fixture.cleanup)

    def test_valid_pin_returns_release(self) -> None:
        self.assertEqual(check_policy.read_pin(self.fixture.root), "1.98.1")

    def test_floating_alias_rejected(self) -> None:
        for channel in ("stable", "beta", "nightly", "1.98", "1.98.1-x86_64-unknown-linux-gnu"):
            with self.subTest(channel=channel):
                self.fixture.write(
                    "rust-toolchain.toml", PIN_TOML.replace('"1.98.1"', f'"{channel}"')
                )
                with self.assertRaises(check_policy.PolicyError):
                    check_policy.read_pin(self.fixture.root)

    def test_omitted_coverage_component_rejected(self) -> None:
        self.fixture.write(
            "rust-toolchain.toml",
            PIN_TOML.replace('["rustfmt", "clippy", "llvm-tools-preview"]', '["rustfmt", "clippy"]'),
        )
        with self.assertRaises(check_policy.PolicyError):
            check_policy.read_pin(self.fixture.root)

    def test_non_minimal_profile_rejected(self) -> None:
        self.fixture.write(
            "rust-toolchain.toml", PIN_TOML.replace('profile = "minimal"', 'profile = "default"')
        )
        with self.assertRaises(check_policy.PolicyError):
            check_policy.read_pin(self.fixture.root)

    def test_unexpected_key_rejected(self) -> None:
        self.fixture.write("rust-toolchain.toml", PIN_TOML + 'targets = ["wasm32-unknown-unknown"]\n')
        with self.assertRaises(check_policy.PolicyError):
            check_policy.read_pin(self.fixture.root)

    def test_missing_pin_file_rejected(self) -> None:
        self.fixture.root.joinpath("rust-toolchain.toml").unlink()
        with self.assertRaises(check_policy.PolicyError):
            check_policy.read_pin(self.fixture.root)

    def test_invalid_pin_toml_rejected(self) -> None:
        self.fixture.write("rust-toolchain.toml", "[toolchain\nchannel = \n")
        with self.assertRaises(check_policy.PolicyError):
            check_policy.read_pin(self.fixture.root)


class ManifestTests(unittest.TestCase):
    def setUp(self) -> None:
        self.fixture = PolicyFixture()
        self.addCleanup(self.fixture.cleanup)

    def test_declaration_free_workspace_passes(self) -> None:
        check_policy.validate_manifests(self.fixture.root, _workspace_paths())

    def test_root_workspace_package_declaration_rejected(self) -> None:
        self.fixture.write(
            "Cargo.toml",
            ROOT_MANIFEST.replace('edition = "2024"', 'edition = "2024"\nrust-version = "1.98.1"'),
        )
        with self.assertRaises(check_policy.PolicyError):
            check_policy.validate_manifests(self.fixture.root, _workspace_paths())

    def test_direct_package_declaration_rejected(self) -> None:
        path = "crates/quervant-core/Cargo.toml"
        self.fixture.write(path, MEMBER_MANIFEST.format(name="quervant-core") + 'rust-version = "1.85"\n')
        with self.assertRaises(check_policy.PolicyError):
            check_policy.validate_manifests(self.fixture.root, _workspace_paths())

    def test_inherited_package_declaration_rejected(self) -> None:
        path = "crates/quervant-objectstore/Cargo.toml"
        self.fixture.write(
            path, MEMBER_MANIFEST.format(name="quervant-objectstore") + "rust-version.workspace = true\n"
        )
        with self.assertRaises(check_policy.PolicyError):
            check_policy.validate_manifests(self.fixture.root, _workspace_paths())

    def test_independent_manifest_declaration_rejected(self) -> None:
        probe = "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2024\"\nrust-version = \"1.85\"\n"
        path = self.fixture.write("benchmarks/pr15i_c/stage_probe/Cargo.toml", probe)
        with self.assertRaises(check_policy.PolicyError):
            check_policy.validate_manifests(self.fixture.root, _workspace_paths() + [path])

    def test_missing_workspace_manifest_rejected(self) -> None:
        self.fixture.root.joinpath("crates/quervant-distributed/Cargo.toml").unlink()
        with self.assertRaises(check_policy.PolicyError):
            check_policy.validate_manifests(self.fixture.root, _workspace_paths())

    def test_invalid_manifest_toml_rejected(self) -> None:
        self.fixture.write("benchmarks/pr15f/reopen_probe/Cargo.toml", "[package\nname =\n")
        with self.assertRaises(check_policy.PolicyError):
            check_policy.validate_manifests(
                self.fixture.root, _workspace_paths() + ["benchmarks/pr15f/reopen_probe/Cargo.toml"]
            )

    def test_duplicate_paths_are_deduplicated(self) -> None:
        self.assertEqual(
            check_policy.unique_paths(["Cargo.toml", "", "Cargo.toml", "a/Cargo.toml"]),
            ["Cargo.toml", "a/Cargo.toml"],
        )


class InstallerPinTests(unittest.TestCase):
    def setUp(self) -> None:
        self.fixture = PolicyFixture()
        self.addCleanup(self.fixture.cleanup)

    def test_matching_installer_pin_passes(self) -> None:
        self.fixture.write("install.sh", "readonly PROJECT_RUST_TOOLCHAIN=1.98.1\n")
        check_policy.validate_installer_pin(self.fixture.root, "1.98.1")

    def test_mismatched_installer_pin_rejected(self) -> None:
        self.fixture.write("install.sh", "readonly PROJECT_RUST_TOOLCHAIN=1.85.0\n")
        with self.assertRaises(check_policy.PolicyError):
            check_policy.validate_installer_pin(self.fixture.root, "1.98.1")

    def test_missing_installer_pin_rejected(self) -> None:
        self.fixture.write("install.sh", "# no pin here\n")
        with self.assertRaises(check_policy.PolicyError):
            check_policy.validate_installer_pin(self.fixture.root, "1.98.1")

    def test_duplicate_installer_pin_rejected(self) -> None:
        self.fixture.write(
            "install.sh",
            "readonly PROJECT_RUST_TOOLCHAIN=1.98.1\nreadonly PROJECT_RUST_TOOLCHAIN=1.98.1\n",
        )
        with self.assertRaises(check_policy.PolicyError):
            check_policy.validate_installer_pin(self.fixture.root, "1.98.1")


class VersionTests(unittest.TestCase):
    def test_exact_versions_pass(self) -> None:
        check_policy.validate_versions(
            "1.98.1",
            "rustc 1.98.1 (48a229cea 2026-09-01)\nbinary: rustc\n",
            "cargo 1.98.1 (797e8a9bc 2026-08-05)\n",
        )

    def test_old_rustc_rejected(self) -> None:
        with self.assertRaises(check_policy.PolicyError):
            check_policy.validate_versions(
                "1.98.1", "rustc 1.85.0 (4d91de4e4 2025-02-17)\n", "cargo 1.98.1 (797e8a9bc 2026-08-05)\n"
            )

    def test_old_cargo_rejected(self) -> None:
        with self.assertRaises(check_policy.PolicyError):
            check_policy.validate_versions(
                "1.98.1", "rustc 1.98.1 (48a229cea 2026-09-01)\n", "cargo 1.85.0 (4d91de4e4 2025-02-17)\n"
            )

    def test_future_release_rejected(self) -> None:
        with self.assertRaises(check_policy.PolicyError):
            check_policy.validate_versions(
                "1.98.1", "rustc 1.99.0 (000000000 2026-10-01)\n", "cargo 1.98.1 (797e8a9bc 2026-08-05)\n"
            )

    def test_suffixed_and_numeric_suffix_rejected(self) -> None:
        for reported in ("1.98.1-nightly", "1.98.10", "1.98.1.1"):
            with self.subTest(reported=reported):
                with self.assertRaises(check_policy.PolicyError):
                    check_policy.validate_versions(
                        "1.98.1",
                        f"rustc {reported} (48a229cea 2026-09-01)\n",
                        "cargo 1.98.1 (797e8a9bc 2026-08-05)\n",
                    )

    def test_wrong_tool_name_rejected(self) -> None:
        with self.assertRaises(check_policy.PolicyError):
            check_policy.validate_versions(
                "1.98.1", "cargo 1.98.1 (797e8a9bc 2026-08-05)\n", "cargo 1.98.1 (797e8a9bc 2026-08-05)\n"
            )

    def test_malformed_or_empty_output_rejected(self) -> None:
        for output in ("", "\n", "rustc\n"):
            with self.subTest(output=output):
                with self.assertRaises(check_policy.PolicyError):
                    check_policy.validate_versions(
                        "1.98.1", output, "cargo 1.98.1 (797e8a9bc 2026-08-05)\n"
                    )


if __name__ == "__main__":
    unittest.main()
