#!/usr/bin/env python3
"""Run an already-compiled disposable C R08 control with an outer timeout."""
import argparse, json, shutil, subprocess
from pathlib import Path

TEST = "index::snapshot::verified_state_cache::perf07c_r08_contention_and_poison_fallbacks"

def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--build-json", required=True, type=Path)
    parser.add_argument("--log", required=True, type=Path)
    parser.add_argument("--marker", required=True)
    args = parser.parse_args()
    timeout = shutil.which("timeout")
    if timeout is None:
        raise SystemExit("BLOCKED: external timeout executable is unavailable")
    executables = set()
    for line in args.build_json.read_text().splitlines():
        item = json.loads(line)
        if (item.get("reason") == "compiler-artifact"
                and item.get("target", {}).get("name") == "quervant_core"
                and item.get("target", {}).get("kind") == ["lib"]
                and item.get("profile", {}).get("test") is True
                and item.get("executable")):
            executables.add(item["executable"])
    if len(executables) != 1:
        raise SystemExit(f"STOP: expected exactly one lib-test binary; got {executables}")
    executable = executables.pop()
    argv = [timeout, "--signal=TERM", "--kill-after=5s", "30s", executable,
            TEST, "--exact", "--nocapture", "--test-threads=1"]
    with args.log.open("xb") as output:
        outcome = subprocess.run(argv, stdout=output, stderr=subprocess.STDOUT, check=False)
    raw = args.log.read_text(errors="replace")
    receipt = {
        "argv": argv,
        "returncode": outcome.returncode,
        "exact_timeout_failure_present": args.marker in raw,
        "one_test_selected": "running 1 test" in raw,
        "one_expected_failure": "test result: FAILED. 0 passed; 1 failed;" in raw,
    }
    print(json.dumps(receipt, indent=2))
    if outcome.returncode != 101 or not all(receipt[k] for k in
            ("exact_timeout_failure_present", "one_test_selected", "one_expected_failure")):
        raise SystemExit("STOP: expected bounded C R08 assertion failure was not observed")

if __name__ == "__main__":
    main()
