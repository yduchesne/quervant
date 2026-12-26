#!/usr/bin/env python3
"""Test-scoped Cargo runner: execute the prebuilt test binary inside the worker."""

from __future__ import annotations

import os
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests" / "fixture"))

import supervisor  # noqa: E402


def main() -> int:
    if len(sys.argv) < 2:
        print("cargo-worker-runner: missing test binary path", file=sys.stderr)
        return 125
    capability = os.environ.get("QUERVANT_FIXTURE_CAPABILITY")
    if not capability:
        print("cargo-worker-runner: fixture capability is unavailable", file=sys.stderr)
        return 125
    try:
        supervisor.require_producer_admission(capability)
        return supervisor._run_in_worker(capability, sys.argv[1], sys.argv[2:])
    except supervisor.FixtureError as exc:
        print(f"cargo-worker-runner: {exc.reason}: {exc.message}", file=sys.stderr)
        if exc.reason == "ADMISSION_CLOSED":
            return supervisor.GUARD_DENIED_EXIT
        return 125


if __name__ == "__main__":
    raise SystemExit(main())
