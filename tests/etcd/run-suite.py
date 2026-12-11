#!/usr/bin/env python3
"""Select and run one real etcd Cargo test target without accepting zero tests.

`run.sh` routes every real suite through this helper. The helper first lists the
target's ignored tests, fails if discovery is unavailable or selects zero tests,
and only then executes the exact serial ignored run. The narrow `--lib --filter`
mode selects exactly one full test name from the library target and fails on a
missing, zero or duplicate match; it exists because some production transaction
seams are crate-private. It never parses test logs for pass/fail; the Cargo exit
status is authoritative.
"""

from __future__ import annotations

import argparse
import subprocess
import sys
from pathlib import Path


def fail(message: str, code: int) -> "NoReturn":  # type: ignore[name-defined]
    print(f"run-suite: {message}", file=sys.stderr)
    raise SystemExit(code)


def list_command(cargo: str, package: str, target: str | None, library: bool) -> list[str]:
    command = [cargo, "test", "--locked", "-p", package]
    if library:
        command.append("--lib")
    else:
        command.extend(["--test", target or ""])
    command.extend(["--", "--ignored", "--list"])
    return command


def ignored_tests(
    cargo: str, package: str, target: str | None, library: bool, filter_text: str | None
) -> int:
    command = list_command(cargo, package, target, library)
    completed = subprocess.run(command, check=False, capture_output=True, text=True)
    if completed.returncode != 0:
        sys.stderr.write(completed.stderr)
        fail(f"listing {filter_text or target} failed", 2)
    names = [
        line.removesuffix(": test")
        for line in completed.stdout.splitlines()
        if line.endswith(": test") and line.strip()
    ]
    if library:
        count = sum(1 for name in names if name == filter_text)
        if count == 0:
            fail(f"{filter_text} selected zero ignored library tests", 3)
        if count != 1:
            fail(f"{filter_text} selected {count} ignored library tests", 3)
    else:
        count = len(names)
        if count == 0:
            fail(f"{target} selected zero ignored tests", 3)
    return count


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cargo", default="cargo")
    parser.add_argument("--package", default="quervant-distributed")
    parser.add_argument("--target")
    parser.add_argument("--lib", action="store_true")
    parser.add_argument("--filter")
    args = parser.parse_args(argv)
    if args.lib:
        if args.target is not None or not args.filter:
            fail("--lib requires --filter and forbids --target", 2)
    else:
        if not args.target or args.filter is not None:
            fail("--target is required outside --lib mode", 2)
        if not Path(args.target).name == args.target:
            fail("target must be a plain test target name", 2)
    count = ignored_tests(args.cargo, args.package, args.target, args.lib, args.filter)
    label = args.filter if args.lib else args.target
    print(f"== {label}: {count} ignored test(s) ==", flush=True)
    command = [args.cargo, "test", "--locked", "-p", args.package]
    if args.lib:
        command.append("--lib")
    else:
        command.extend(["--test", args.target])
    command.extend(["--", "--ignored", "--test-threads=1"])
    if args.lib:
        command.extend(["--exact", args.filter])
    completed = subprocess.run(command, check=False)
    return completed.returncode


if __name__ == "__main__":
    raise SystemExit(main())
