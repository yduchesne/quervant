#!/usr/bin/env python3
"""Independent D03 real-etcd log oracle (plan §9.2).

Validates the exact six-parent roster, ordered member READY/REAP receipts,
restart identity for R04, and one clean libtest summary. Never infers from
timing; fails closed on malformed, duplicate, unknown or out-of-order input.
"""

from collections import Counter
from pathlib import Path
import re
import sys

NAMES = {
    "R01": "d03_r01_atomic_bootstrap_and_leader_election",
    "R02": "d03_r02_deterministic_placement_reports_and_drain",
    "R03": "d03_r03_client_partition_and_automatic_coordinator_failover",
    "R04": "d03_r04_real_raft_member_failure_quorum_loss_and_recovery",
    "R05": "d03_r05_node_incarnation_schema_and_tombstone_reconcile",
    "R06": "d03_r06_scoped_mtls_rbac_and_wrong_cluster",
}
READY = re.compile(
    r"D03_MEMBER_READY case=(R\d\d) member=([123]) run=([12]) pid=([0-9]+) "
    r"native=([0-9]+) member_id=([0-9]+) port=([0-9]+) version=3\.6\.17"
)
REAP = re.compile(
    r"D03_MEMBER_REAP case=(R\d\d) member=([123]) run=([12]) pid=([0-9]+) "
    r"native=([0-9]+) member_id=([0-9]+)"
)
PASS = re.compile(r"D03_REAL_PASS case=(R\d\d)")
SUMMARY = re.compile(
    r"test result: ok\. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;.*"
)


def require(ok, why):
    if not ok:
        raise SystemExit("D03_REAL_ETCD_GATE_FAIL " + why)


def validate(path):
    by_name = {v: k for k, v in NAMES.items()}
    seen = Counter()
    passed = set()
    ready = {}
    reaped = set()
    active = None
    running = 0
    summaries = 0
    for raw in Path(path).open(encoding="utf-8", errors="replace"):
        line = raw.strip()
        if line.startswith("running ") and line.endswith(" tests"):
            require(line == "running 6 tests", "BAD_COUNT")
            require(active is None and not seen, "BAD_RUNNING_ORDER")
            running += 1
        if line.startswith("test ") and not line.startswith("test result:"):
            match = re.match(r"^test (d03_r\d\d_\w+) \.\.\.", line)
            require(match is not None and match.group(1) in by_name, "BAD_PARENT")
            require(running == 1 and summaries == 0 and active is None, "PARENT_ORDER")
            name = match.group(1)
            seen[name] += 1
            require(seen[name] == 1, "DUPLICATE_PARENT")
            active = by_name[name]
        if line.startswith("D03_MEMBER_READY"):
            m = READY.fullmatch(line)
            require(m is not None, "MALFORMED_READY")
            case, member, run, pid, native, mid, port = m.groups()
            member, run, pid, native, mid, port = map(
                int, (member, run, pid, native, mid, port)
            )
            key = (case, member, run)
            require(case == active and case not in passed and key not in ready, "UNEXPECTED_READY")
            require(
                0 < pid <= 0xFFFFFFFF
                and 0 < native <= 0xFFFFFFFFFFFFFFFF
                and 0 < mid <= 0xFFFFFFFFFFFFFFFF
                and 1 <= port <= 65535,
                "BAD_IDENTITY",
            )
            live = [v for k, v in ready.items() if k[0] == case and k not in reaped]
            require(
                all(v[0] != pid and v[3] != port and v[2] != mid for v in live),
                "DUPLICATE_LIVE_IDENTITY",
            )
            if run == 1:
                previous = [v for k, v in ready.items() if k[0] == case and k[2] == 1]
                require(
                    all(
                        v[1] == native and v[2] != mid and v[3] != port and v[0] != pid
                        for v in previous
                    ),
                    "INITIAL_IDENTITY",
                )
            else:
                first = (case, member, 1)
                require(
                    case == "R04"
                    and first in reaped
                    and all((case, i, 1) in ready for i in (1, 2, 3)),
                    "UNEXPECTED_RESTART",
                )
                old = ready[first]
                require(old[0] != pid and old[1:] == (native, mid, port), "RESTART_IDENTITY")
                require(
                    sum(k[0] == case and k[2] == 2 for k in ready) < 2,
                    "TOO_MANY_RESTARTS",
                )
            ready[key] = (pid, native, mid, port)
        elif line.startswith("D03_MEMBER_REAP"):
            m = REAP.fullmatch(line)
            require(m is not None, "MALFORMED_REAP")
            case, member, run, pid, native, mid = m.groups()
            key = (case, int(member), int(run))
            require(case == active and key in ready and key not in reaped, "UNEXPECTED_REAP")
            require(ready[key][:3] == (int(pid), int(native), int(mid)), "REAP_IDENTITY")
            reaped.add(key)
        elif line.startswith("D03_REAL_PASS"):
            m = PASS.fullmatch(line)
            require(m is not None, "MALFORMED_PASS")
            case = m.group(1)
            require(case == active and case not in passed, "UNEXPECTED_PASS")
            keys = {k for k in ready if k[0] == case}
            require({(case, i, 1) for i in (1, 2, 3)} <= keys, "MISSING_INITIAL")
            require(
                sum(k[2] == 2 for k in keys) == (2 if case == "R04" else 0),
                "MISSING_RESTART",
            )
            require(keys <= reaped, "MISSING_MEMBER_REAP")
            passed.add(case)
            active = None
        if line.startswith("test result:"):
            require(
                SUMMARY.fullmatch(line) is not None
                and active is None
                and passed == set(NAMES),
                "BAD_SUMMARY",
            )
            summaries += 1
    require(running == 1 and summaries == 1, "MISSING_OR_DUPLICATE_SUMMARY")
    require(
        seen == Counter(NAMES.values()) and passed == set(NAMES) and active is None,
        "INCOMPLETE_PARENT_ROSTER",
    )
    require(len(ready) == 20 and set(ready) == reaped, "INCOMPLETE_MEMBER_ROSTER")
    print("D03_REAL_ETCD_GATE_PASS parents=6 members=20")


if __name__ == "__main__":
    require(len(sys.argv) == 2, "ARGS")
    validate(sys.argv[1])
