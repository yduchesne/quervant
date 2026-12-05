#!/usr/bin/env python3
"""Fail-closed required-status aggregation for the standard CI workflow.

The final ``rust`` job feeds ``toJSON(needs)`` through ``NEEDS_JSON``.  This
helper applies an independent literal selection table: a scope passes only
when every selected job succeeded and every omitted job skipped.  Failures,
cancellations, missing jobs, malformed results and unknown scope values all
fail.
"""

from __future__ import annotations

import json
import os
import sys
from typing import Any

SCOPE_DOCS = "DOCS"
SCOPE_RPC = "RPC"
SCOPE_BENCHMARK = "BENCHMARK"
SCOPE_FULL = "FULL"
SCOPES = (SCOPE_DOCS, SCOPE_RPC, SCOPE_BENCHMARK, SCOPE_FULL)

JOB_ORDER = (
    "scope",
    "workspace",
    "etcd-catalog",
    "rustfs",
    "benchmark-adapter-contract",
    "python-benchmark-framework",
)
DEPENDENT_JOBS = JOB_ORDER[1:]
ALLOWED_RESULTS = frozenset({"success", "failure", "cancelled", "skipped"})

# Independent literal table; deliberately not imported from the classifier.
SELECTION: dict[str, dict[str, bool]] = {
    SCOPE_DOCS: {
        "workspace": False,
        "etcd-catalog": False,
        "rustfs": False,
        "benchmark-adapter-contract": False,
        "python-benchmark-framework": False,
    },
    SCOPE_RPC: {
        "workspace": True,
        "etcd-catalog": True,
        "rustfs": False,
        "benchmark-adapter-contract": False,
        "python-benchmark-framework": False,
    },
    SCOPE_BENCHMARK: {
        "workspace": True,
        "etcd-catalog": False,
        "rustfs": False,
        "benchmark-adapter-contract": True,
        "python-benchmark-framework": True,
    },
    SCOPE_FULL: {
        "workspace": True,
        "etcd-catalog": True,
        "rustfs": True,
        "benchmark-adapter-contract": True,
        "python-benchmark-framework": True,
    },
}


class GateError(Exception):
    """A fail-closed gate result with a fixed reason."""


def _no_duplicate_keys(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    result: dict[str, Any] = {}
    for key, value in pairs:
        if key in result:
            raise GateError(f"DUPLICATE_KEY {key!r}")
        result[key] = value
    return result


def _load_needs(text: str) -> dict[str, Any]:
    try:
        needs = json.loads(text, object_pairs_hook=_no_duplicate_keys)
    except json.JSONDecodeError:
        raise GateError("NEEDS_JSON_MALFORMED") from None
    if not isinstance(needs, dict):
        raise GateError("NEEDS_JSON_NOT_OBJECT")
    return needs


def _job_result(needs: dict[str, Any], name: str) -> str:
    job = needs.get(name)
    if not isinstance(job, dict):
        raise GateError(f"MISSING_JOB {name}")
    unknown = set(job) - {"result", "outputs"}
    if unknown:
        raise GateError(f"UNKNOWN_JOB_FIELD {name}")
    result = job.get("result")
    if not isinstance(result, str) or result not in ALLOWED_RESULTS:
        raise GateError(f"MALFORMED_RESULT {name}")
    return result


def _scope_value(needs: dict[str, Any]) -> str:
    if _job_result(needs, "scope") != "success":
        raise GateError("SCOPE_JOB_NOT_SUCCESS")
    scope_job = needs["scope"]
    outputs = scope_job.get("outputs")
    if not isinstance(outputs, dict):
        raise GateError("SCOPE_OUTPUTS_MISSING")
    if set(outputs) != {"scope"}:
        raise GateError("SCOPE_OUTPUTS_UNKNOWN")
    value = outputs.get("scope")
    if not isinstance(value, str) or value not in SCOPES:
        raise GateError("SCOPE_VALUE_INVALID")
    return value


def evaluate(needs: dict[str, Any]) -> str:
    """Validate every direct dependency and return the accepted scope."""

    unknown = set(needs) - set(JOB_ORDER)
    if unknown:
        raise GateError(f"UNKNOWN_JOB {sorted(unknown)[0]}")
    missing = set(JOB_ORDER) - set(needs)
    if missing:
        raise GateError(f"MISSING_JOB {sorted(missing)[0]}")
    scope = _scope_value(needs)
    table = SELECTION[scope]
    for name in DEPENDENT_JOBS:
        result = _job_result(needs, name)
        outputs = needs[name].get("outputs")
        if outputs not in (None, {}):
            raise GateError(f"UNEXPECTED_JOB_OUTPUTS {name}")
        expected = "success" if table[name] else "skipped"
        if result != expected:
            raise GateError(f"JOB_RESULT_MISMATCH {name} expected={expected} actual={result}")
    return scope


def main(argv: list[str] | None = None) -> int:
    del argv
    text = os.environ.get("NEEDS_JSON")
    if text is None:
        print("QA_GATE_FAIL NEEDS_JSON_MISSING", file=sys.stderr)
        return 1
    try:
        needs = _load_needs(text)
        scope = evaluate(needs)
    except GateError as exc:
        print(f"QA_GATE_FAIL {exc}", file=sys.stderr)
        return 1
    print(f"QA_GATE_PASS scope={scope}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
