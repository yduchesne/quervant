#!/usr/bin/env python3
"""Narrow Markdown link-delta tests against real temporary Git repositories."""

from __future__ import annotations

import io
import os
import subprocess
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

import check_docs


def git(root: Path, *args: str) -> str:
    completed = subprocess.run(
        ["git", "-C", str(root), *args], check=True, capture_output=True
    )
    return completed.stdout.decode("utf-8").strip()


class DocRepo:
    def __init__(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name).resolve()
        git(self.root, "init", "-q", "-b", "main")
        git(self.root, "config", "user.name", "QA Test")
        git(self.root, "config", "user.email", "qa@example.invalid")
        git(self.root, "config", "commit.gpgsign", "false")
        self.write("README.md", "base\n")
        self.base = self.commit("base")

    def cleanup(self) -> None:
        self._tmp.cleanup()

    def write(self, path: str, text: str) -> None:
        target = self.root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text, encoding="utf-8")

    def commit(self, message: str = "change") -> str:
        git(self.root, "add", "-A")
        git(self.root, "commit", "-q", "-m", message)
        return git(self.root, "rev-parse", "HEAD")

    def check(self, *paths: str) -> None:
        check_docs.run_link_check(self.root, self.base, git(self.root, "rev-parse", "HEAD"), paths)


class LinkDeltaTests(unittest.TestCase):
    def setUp(self) -> None:
        self.repo = DocRepo()
        self.addCleanup(self.repo.cleanup)
        self.repo.write("docs/target.md", "line one\nline two\n")
        self.repo.base = self.repo.commit("target")

    def test_dct01_valid_relative_file_link(self) -> None:
        self.repo.write("docs/index.md", "[target](target.md)\n")
        head = self.repo.commit()
        self.repo.check("docs/index.md")

    def test_dct02_parent_relative_target_inside_root(self) -> None:
        self.repo.write("docs/sub/page.md", "[parent](../target.md)\n")
        self.repo.commit()
        self.repo.check("docs/sub/page.md")

    def test_dct03_missing_target_fails(self) -> None:
        self.repo.write("docs/index.md", "[missing](missing.md)\n")
        self.repo.commit()
        with self.assertRaises(check_docs.LinkCheckError):
            self.repo.check("docs/index.md")

    def test_dct04_escape_and_symlink_fail(self) -> None:
        self.repo.write("docs/index.md", "[escape](../../outside.md)\n")
        self.repo.commit()
        with self.assertRaises(check_docs.LinkCheckError):
            self.repo.check("docs/index.md")

        base = git(self.repo.root, "rev-parse", "HEAD")
        os.symlink("target.md", self.repo.root / "docs" / "alias.md")
        self.repo.commit("symlink")
        self.repo.write("docs/page.md", "[alias](alias.md)\n")
        head = self.repo.commit()
        with self.assertRaises(check_docs.LinkCheckError):
            check_docs.run_link_check(self.repo.root, base, head, ["docs/page.md"])

    def test_dct05_external_and_fenced_code_ignored(self) -> None:
        self.repo.write(
            "docs/index.md",
            "[web](https://example.com/x) [mail](mailto:qa@example.invalid)\n"
            "\n"
            "```markdown\n"
            "[broken](missing.md)\n"
            "```\n"
            "\n"
            "Inline `[broken](missing.md)` example.\n",
        )
        self.repo.commit()
        self.repo.check("docs/index.md")

    def test_dct06_preexisting_bad_link_is_not_new(self) -> None:
        self.repo.write("docs/index.md", "[bad](missing.md)\n")
        base = self.repo.commit("bad base")
        self.repo.write("docs/index.md", "[bad](missing.md)\n[good](target.md)\n")
        head = self.repo.commit("add good")
        check_docs.run_link_check(self.repo.root, base, head, ["docs/index.md"])

    def test_dct07_line_anchors(self) -> None:
        self.repo.write("docs/index.md", "[valid](target.md#L2)\n")
        self.repo.commit()
        self.repo.check("docs/index.md")

        base = git(self.repo.root, "rev-parse", "HEAD")
        self.repo.write("docs/index.md", "[invalid](target.md#L99)\n")
        head = self.repo.commit()
        with self.assertRaises(check_docs.LinkCheckError):
            check_docs.run_link_check(self.repo.root, base, head, ["docs/index.md"])

    def test_dct08_deleted_markdown_is_not_read(self) -> None:
        self.repo.write("docs/gone.md", "[broken](missing.md)\n")
        base = self.repo.commit("add gone")
        git(self.repo.root, "rm", "-q", "docs/gone.md")
        head = self.repo.commit("delete gone")
        check_docs.run_link_check(self.repo.root, base, head, ["docs/gone.md"])

    def test_dct09_cli_fails_without_scope_output(self) -> None:
        self.repo.write("docs/index.md", "[broken](missing.md)\n")
        head = self.repo.commit()
        stdout = io.StringIO()
        stderr = io.StringIO()
        with redirect_stdout(stdout), redirect_stderr(stderr):
            code = check_docs.main(
                [
                    "--root",
                    str(self.repo.root),
                    "--base",
                    self.repo.base,
                    "--head",
                    head,
                    "--path",
                    "docs/index.md",
                ]
            )
        self.assertEqual(code, 1)
        self.assertNotIn("scope=", stdout.getvalue())
        self.assertIn("LINK_CHECK_FAIL", stderr.getvalue())


if __name__ == "__main__":
    unittest.main()
