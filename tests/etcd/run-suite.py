#!/usr/bin/env python3
"""Select and run one real etcd Cargo test target without accepting zero tests.

`run.sh` routes every real suite through this helper. The helper first lists the
target's ignored tests, fails if discovery is unavailable or selects zero tests,
and only then executes the exact serial ignored run. It never parses test logs
for pass/fail; the Cargo exit status is authoritative.
"""

from __future__ import annotations

import argparse
import subprocess
import sys
from pathlib import Path


def fail(message: str, code: int) -> "NoReturn":  # type: ignore[name-defined]
    print(f"run-suite: {message}", file=sys.stderr)
    raise SystemExit(code)


def ignored_tests(cargo: str, package: str, target: str) -> int:
    command = [
        cargo,
        "test",
        "--locked",
        "-p",
        package,
        "--test",
        target,
        "--",
        "--ignored",
        "--list",
    ]
    completed = subprocess.run(command, check=False, capture_output=True, text=True)
    if completed.returncode != 0:
        sys.stderr.write(completed.stderr)
        fail(f"listing {target} failed", 2)
    count = sum(
        1
        for line in completed.stdout.splitlines()
        if line.endswith(": test") and line.strip()
    )
    if count == 0:
        fail(f"{target} selected zero ignored tests", 3)
    return count


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cargo", default="cargo")
    parser.add_argument("--package", default="quervant-distributed")
    parser.add_argument("--target", required=True)
    args = parser.parse_args(argv)
    if not Path(args.target).name == args.target or not args.target:
        fail("target must be a plain test target name", 2)
    count = ignored_tests(args.cargo, args.package, args.target)
    print(f"== {args.target}: {count} ignored test(s) ==", flush=True)
    completed = subprocess.run(
        [
            args.cargo,
            "test",
            "--locked",
            "-p",
            args.package,
            "--test",
            args.target,
            "--",
            "--ignored",
            "--test-threads=1",
        ],
        check=False,
    )
    return completed.returncode


if __name__ == "__main__":
    raise SystemExit(main())
