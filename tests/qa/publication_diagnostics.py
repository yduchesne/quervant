"""Bounded, advisory observations for one failed Cargo invocation.

No observation participates in proof, case selection, outcome or retry decisions.
Only this module converts untrusted, private test observations to retained data.
"""

from __future__ import annotations

import argparse
import json
import os
import sys

from rust_diagnostics import valid_failure
from run_artifact import (
    ArtifactError, CASE_ID_RE, MAX_RESULT_BYTES, _read_private_file,
    _write_bytes_no_replace, read_cases, validate_private_dir,
)


def counters(names):
    return dict.fromkeys(names.split(), int)


# Closed vocabulary at BOTH boundaries. No display/debug errors, identifiers
# from service responses, payloads, paths, endpoints or arbitrary strings.
SCHEMAS = {
    "bootstrap": {
        "phase": ("setup", "membership", "slow_lease", "publish", "materialize",
                  "interrupt", "expiry", "successor", "reconcile", "quarantine",
                  "shutdown", "pause_control", "pause_expiry", "pause_shutdown"),
    },
    "lease": counters("before after"),
    "shutdown": counters("success complete"),
    "activation": {"phase": ("cleanup", "arrival_error", "completion_error", "revocation_verified")},
    "host_exit": {
        **counters("code signal forced bytes"),
        "capture": ("complete", "timed_out", "exceeded_cap", "io_error"),
        "marker": ("none", "HOST_CONTROL_FATAL", "HOST_ROOT_LOCK_BUSY", "HOST_ROOT_LOCK_FAILED",
                   "HOST_TASK_FAILED", "HOST_SERVER_FAILED", "HOST_INVALID_CONFIG",
                   "HOST_ENVIRONMENT_REJECTED", "HOST_LISTENER_BIND", "HOST_STORE_CONFIG",
                   "HOST_TLS_CONFIG", "HOST_UNSAFE_FILE", "HOST_CONFIG_UNAVAILABLE",
                   "HOST_INVALID_ARGUMENTS"),
    },
    "prepare": {
        "document": ("alpha", "beta", "gamma", "other"),
        "cause": ("not_found", "exists", "corrupt", "integrity", "length", "limit",
                  "conflict", "unsupported", "cancelled", "storage", "io", "segment",
                  "publication_pending", "recovery_required", "invalid_current", "index"),
        "operation": ("none", "open", "create", "mkdir", "read", "write", "sync",
                      "rename", "dir_sync", "delete", "exists", "atomic_write",
                      "cache_fill", "other"),
        "io": ("none", "timeout", "denied", "space", "connection", "missing",
               "interrupted", "other"),
    },
    "probe": {
        "phase": ("initial_empty", "restored_committed", "other_writer"),
        "last": ("unavailable", "writer_empty", "writer_committed", "released",
                 "reader_empty", "reader_committed", "call_error"),
        "last_error": ("none", "local", "remote", "protocol", "connect", "tls_or_connect",
                       "grpc_status", "deadline", "closed"),
        **counters("elapsed_ms attempts unavailable errors domain grpc"),
    },
    "transport": counters("lookups calls attempts connects cached permits_free control_bytes"),
    "service": counters("observed predispatch writer_opens qpub_reads evidence "
                        "admission_closed cleanup_pending unsettled"),
    "host": counters("paused gated views views_done control_connects dials reconciles "
                     "reconciles_done cycles reports"),
    "writer": {
        "state": ("READY", "EMPTY", "OPENING", "DRAINING", "RELEASED", "UNAVAILABLE"),
        "target": ("NONE", "EMPTY", "COMMITTED"),
        **counters("operation generation"),
    },
    "child": {"command": ("STAT", "HOSTOBS", "STATUS"),
              "issue": ("send_failed", "missing_reply", "invalid_reply")},
    "sync_wait": {
        "phase": ("stable",),
        "reason": ("inactivity", "overall_expiry", "duplicate_or_regression",
                   "malformed_frame", "oversized_frame", "unknown_qv_frame",
                   "closed_stream", "read_error", "frame_cap", "invariant"),
        "invariant": ("none", "cycle_overflow", "records", "tasks_started",
                      "queued", "unsettled_tasks", "pins", "reader_core_opens",
                      "writer_core_opens", "authority_channels", "peak_reader_slots",
                      "peak_writer_slots", "peak_materialization_slots",
                      "control_physical_dials", "control_view_attempts",
                      "control_view_completions", "reconcile_attempts",
                      "reconcile_completions", "reader_qpub_reads", "writer_qpub_reads"),
        **counters("target_cycles baseline_cycles last_valid_present last_cycles "
                   "last_records last_tasks_started last_queued last_unsettled_tasks "
                   "last_pins last_reader_core_opens last_writer_core_opens "
                   "last_reader_qpub_reads last_writer_qpub_reads last_authority_channels "
                   "last_control_view_attempts last_control_view_completions "
                   "last_control_connect_attempts last_control_physical_dials "
                   "last_reconcile_attempts last_reconcile_completions "
                   "last_peak_reader_slots last_peak_writer_slots "
                   "last_peak_materialization_slots frames elapsed_ms idle_ms"),
    },
    "case_probe": {
        "phase": ("authority_t1_second_publish", "authority_t3_second_publish",
                  "authority_t5_second_publish", "writer_publish", "placement_setup",
                  "placement_negative", "placement_local_open",
                  "placement_guarded_drain", "placement_cleanup",
                  "r09_one_setup", "r09_one_parked", "r09_one_bound",
                  "r09_one_release", "r09_one_settlement", "r09_one_cleanup",
                  "r09_two_setup", "r09_two_parked", "r09_two_bound",
                  "r09_two_release", "r09_two_settlement", "r09_two_cleanup"),
        "outcome": ("begin", "complete", "committed_current", "committed_historical",
                    "conflict", "rejected", "outcome_unknown", "cancelled",
                    "failed_not_authorized", "failed_not_admitted", "failed_candidate",
                    "failed_metadata", "failed_deadline", "failed_unavailable",
                    "failed_outcome_unknown", "unknown_result",
                    "call_error_local_validation", "call_error_remote",
                    "call_error_transport_connect", "call_error_transport_tls_or_connect",
                    "call_error_transport_status", "call_error_transport_deadline",
                    "call_error_transport_closed", "call_error_protocol_reply",
                    "call_error_protocol_transcript"),
    },
}
RESOURCE_FIELDS = ("tmp_free_mib", "tmp_free_inodes", "repo_free_mib", "mem_available_mib")


def require(condition):
    if not condition:
        raise ArtifactError("invalid diagnostic evidence")


def number(value):
    return type(value) is int and 0 <= value < 2**63


def check_event(kind, fields):
    require(type(kind) is str and kind in SCHEMAS and type(fields) is dict)
    schema = SCHEMAS[kind]
    require(fields.keys() == schema.keys())
    for name, allowed in schema.items():
        value = fields[name]
        if kind == "lease" and type(value) is int and value == -1:
            continue  # etcd reports -1 for an expired lease.
        if name == "control_bytes" and value is None:
            continue
        if kind == "sync_wait" and name == "last_valid_present":
            require(type(value) is int and value in (0, 1))
            continue
        require(number(value) if allowed is int else value in allowed)


def unique_fields(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs))
    return result


def observations(directory):
    raw = _read_private_file(directory, "observations.jsonl", MAX_RESULT_BYTES)
    events = {}
    for line in raw.splitlines():
        event = json.loads(line, object_pairs_hook=unique_fields)
        require(type(event) is dict)
        kind = event.pop("kind", None)
        check_event(kind, event)
        # Phase checkpoints replace their predecessors. Keep only the last
        # snapshot per kind, even for a long-running test.
        events[kind] = event
    return events


def invocation(directory, selected):
    """A broad invocation must identify one failure before attributing it."""
    events = observations(directory)
    try:
        raw = _read_private_file(directory, "failure.json", MAX_RESULT_BYTES)
    except ArtifactError:
        # Older writers may have only typed events. Never infer a panic.
        require(selected)
        return selected, events
    summary = json.loads(raw, object_pairs_hook=unique_fields)
    require(type(summary) is dict and summary.keys() == {"failed", "multiple", "detail"})
    failed = summary["failed"]
    require(failed is None or (type(failed) is str and CASE_ID_RE.fullmatch(failed)))
    require(summary["multiple"] is False and valid_failure(summary["detail"]))
    require((selected and failed in (None, selected)) or (not selected and failed))
    return selected or failed, {"failure": summary["detail"], **events}


def resources():
    result = {}
    for label, path in (("tmp", os.environ.get("TMPDIR") or "/tmp"), ("repo", ".")):
        try:
            fs = os.statvfs(path)
            result[label + "_free_mib"] = fs.f_bavail * fs.f_frsize // 1048576
            if label == "tmp" and fs.f_favail >= 0:
                result["tmp_free_inodes"] = fs.f_favail
        except OSError:
            pass
    try:
        with open("/proc/meminfo", encoding="ascii") as stream:
            for line in stream:
                if line.startswith("MemAvailable:"):
                    result["mem_available_mib"] = int(line.split()[1]) // 1024
                    break
    except (OSError, ValueError, IndexError):
        pass
    return result


def retain(directory, report):
    require(type(report) is dict and report.keys() == {
        "version", "case", "elapsed_s", "exit_code", "resources", "observations"
    })
    require(number(report["version"]) and report["version"] == 1)
    require(CASE_ID_RE.fullmatch(report["case"]) and number(report["elapsed_s"]))
    require(number(report["exit_code"]) and 1 <= report["exit_code"] <= 255)
    require(type(report["resources"]) is dict and type(report["observations"]) is dict)
    for key, value in report["resources"].items():
        require(key in RESOURCE_FIELDS and number(value))
    for kind, fields in report["observations"].items():
        if kind == "failure":
            require(valid_failure(fields))
        else:
            check_event(kind, fields)
    data = json.dumps(report, separators=(",", ":")).encode("ascii") + b"\n"
    fd = validate_private_dir(directory)
    try:
        _write_bytes_no_replace(fd, "diagnostics.json", data)
    finally:
        os.close(fd)
    # Keep the failure context inside the orchestrator's bounded stderr tail.
    summary = data.decode("ascii").strip()
    if len(summary) > 1350:
        summary = summary[:1300] + "... see diagnostics.json"
    print("publication diagnostics", summary, file=sys.stderr)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--dir", required=True)
    parser.add_argument("--destination", required=True)
    parser.add_argument("--case")
    parser.add_argument("--elapsed", type=int)
    parser.add_argument("--status", type=int)
    args = parser.parse_args()
    if args.case is not None:
        case, events = invocation(args.dir, args.case)
        report = {"version": 1, "case": case, "elapsed_s": args.elapsed,
                  "exit_code": args.status, "resources": resources(),
                  "observations": events}
    else:
        raw = _read_private_file(args.dir, "diagnostics.json", MAX_RESULT_BYTES)
        report = json.loads(raw, object_pairs_hook=unique_fields)
        failed = [case["id"] for case in read_cases(args.dir) if case["status"] == "FAIL"]
        require(failed == [report["case"]])
    retain(args.destination, report)


if __name__ == "__main__":
    try:
        main()
    except Exception:
        # Never echo malformed input, exception details or paths.
        sys.exit("publication diagnostics unavailable")
