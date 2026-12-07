"""Exercise the pinned etcd installer's version admission without network I/O."""

from __future__ import annotations

import hashlib
import os
import re
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path

INSTALLER = Path(__file__).resolve().parents[1] / "etcd" / "install-fixture.sh"
VERSION = "3.6.17"
DIRNAME = f"etcd-v{VERSION}-linux-amd64"


class EtcdInstallerVersionTests(unittest.TestCase):
    def run_installer(
        self, etcd_output: str, etcdctl_output: str
    ) -> subprocess.CompletedProcess[str]:
        with tempfile.TemporaryDirectory(prefix="quervant-etcd-version-") as tmp:
            root = Path(tmp)
            binaries = root / DIRNAME
            binaries.mkdir()
            for name, arg, body in (
                ("etcd", "--version", etcd_output),
                ("etcdctl", "version", etcdctl_output),
            ):
                binary = binaries / name
                binary.write_text(
                    '#!/usr/bin/env bash\nset -euo pipefail\n'
                    f'[ "$#" -eq 1 ] && [ "$1" = "{arg}" ] || exit 2\n'
                    + body + "\n",
                    encoding="utf-8",
                )
                binary.chmod(0o755)
            archive = root / "fixture.tar.gz"
            with tarfile.open(archive, "w:gz") as tar:
                tar.add(binaries, arcname=DIRNAME)
            # Only this temporary copy uses the synthetic archive's pins.
            # Real size/hash verification, extraction and version admission run.
            digest = hashlib.sha256(archive.read_bytes()).hexdigest()
            script = INSTALLER.read_text(encoding="utf-8")
            for key, value in (("SHA256", digest), ("SIZE", str(archive.stat().st_size))):
                script, replaced = re.subn(
                    rf'(?m)^{key}="[^"\n]+"$', f'{key}="{value}"', script
                )
                self.assertEqual(replaced, 1)
            installer = root / "install-fixture.sh"
            installer.write_text(script, encoding="utf-8")
            tools = root / "bin"
            tools.mkdir()
            curl = tools / "curl"
            curl.write_text(
                '#!/usr/bin/env python3\n'
                'import os, shutil, sys\n'
                'shutil.copyfile(os.environ["TEST_ETCD_ARCHIVE"], '
                'sys.argv[sys.argv.index("--output") + 1])\n',
                encoding="utf-8",
            )
            curl.chmod(0o755)
            dest = root / "owned fixture"
            dest.mkdir()
            result = subprocess.run(
                ["bash", str(installer), str(dest)],
                env={**os.environ, "PATH": f"{tools}{os.pathsep}{os.environ['PATH']}",
                     "TEST_ETCD_ARCHIVE": str(archive)},
                capture_output=True, text=True, timeout=20, check=False,
            )
            if result.returncode == 0:
                self.assertEqual(result.stdout.splitlines(), [
                    f"etcd_bin={dest / DIRNAME / 'etcd'}",
                    f"etcdctl_bin={dest / DIRNAME / 'etcdctl'}",
                    f"archive_sha256={digest}",
                ])
            return result

    def test_version_producers_finish_after_matching_first_line(self) -> None:
        # More than a pipe buffer of subsequent output makes an early-closing
        # grep -q deterministically fail the producer under pipefail.
        tail = "\nprintf '%*s\\n' 2097152 ''"
        for binary in ("etcd", "etcdctl"):
            with self.subTest(binary=binary):
                etcd = f"printf 'etcd Version: {VERSION}\\n'"
                etcdctl = f"printf 'etcdctl version: {VERSION}\\n'\nprintf 'API version: 3.6\\n'"
                if binary == "etcd":
                    etcd += tail
                else:
                    etcdctl += tail
                result = self.run_installer(etcd, etcdctl)
                self.assertEqual(result.returncode, 0, result.stderr)

    def test_versions_must_match_exact_literal_lines(self) -> None:
        for binary, label in (("etcd", "etcd Version"), ("etcdctl", "etcdctl version")):
            for wrong in (f"{label}: 3.6.18", f"{label}: 3x6y17", f"prefix {label}: {VERSION}",
                          f"{label}: {VERSION}-dev"):
                with self.subTest(binary=binary, output=wrong):
                    etcd = f"printf 'etcd Version: {VERSION}\\n'"
                    etcdctl = f"printf 'etcdctl version: {VERSION}\\n'"
                    if binary == "etcd":
                        etcd = f"printf '{wrong}\\n'"
                    else:
                        etcdctl = f"printf '{wrong}\\n'"
                    result = self.run_installer(etcd, etcdctl)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn(f"unexpected {binary} version", result.stderr)
                    self.assertEqual(result.stdout, "")

    def test_matching_version_does_not_mask_command_failure(self) -> None:
        for binary in ("etcd", "etcdctl"):
            with self.subTest(binary=binary):
                etcd = f"printf 'etcd Version: {VERSION}\\n'"
                etcdctl = f"printf 'etcdctl version: {VERSION}\\n'"
                if binary == "etcd":
                    etcd += "\nexit 7"
                else:
                    etcdctl += "\nexit 7"
                result = self.run_installer(etcd, etcdctl)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(f"{binary} version command failed", result.stderr)
                self.assertEqual(result.stdout, "")


if __name__ == "__main__":
    unittest.main()
