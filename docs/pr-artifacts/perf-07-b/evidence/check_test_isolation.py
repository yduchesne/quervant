#!/usr/bin/env python3
"""Check B-only test additions and inherited cfg(test) modules exactly."""
import argparse
import hashlib
import json
import re
import subprocess
from pathlib import Path
from admit_source import function_span, matching_brace

TEST_ONLY_FILES = [
    "crates/quervant-core/src/search/execute.rs",
    "crates/quervant-core/src/search/unified.rs",
    "crates/quervant-core/tests/perf06_c2_physical.rs",
    "crates/quervant-core/tests/pr15g_b_rustfs.rs",
]
MODULE_FILES = [
    "crates/quervant-core/src/segment/reader.rs",
    "crates/quervant-core/src/segment/postings.rs",
]
BEGIN, END = "// PERF07B_TESTS_BEGIN", "// PERF07B_TESTS_END"


def git(root, *args):
    return subprocess.check_output(["git", "-C", str(root), *args])


def strip_one_block(text):
    starts = list(re.finditer(r"(?m)^[ \t]*" + re.escape(BEGIN) + r"\n", text))
    ends = list(re.finditer(r"(?m)^[ \t]*" + re.escape(END) + r"\n", text))
    if len(starts) != 1 or len(ends) != 1 or starts[0].end() > ends[0].start():
        raise ValueError("expected exactly one ordered B test marker block")
    return text[:starts[0].start()] + text[ends[0].end():]


def test_modules(text):
    pattern = re.compile(r"(?m)^#\[cfg\(test\)\]\n(?:pub\(crate\) )?mod ([A-Za-z_]\w*) \{")
    found = {}
    for match in pattern.finditer(text):
        name = match.group(1)
        if name in found:
            raise ValueError("duplicate cfg(test) module " + name)
        end = matching_brace(text, match.end() - 1)
        found[name] = text[match.start():end + 1]
    return found


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("root")
    parser.add_argument("base")
    parser.add_argument("red")
    parser.add_argument("tested")
    args = parser.parse_args()
    root = Path(args.root).resolve()
    for rev in [args.base, args.red, args.tested]:
        if not re.fullmatch(r"[0-9a-f]{40}", rev):
            raise ValueError("full commit IDs required")
    def read(rev, path):
        return git(root, "show", f"{rev}:{path}").decode("utf-8")
    failures, checked = [], []
    for path in TEST_ONLY_FILES:
        old, new = read(args.base, path), read(args.tested, path)
        if BEGIN in old or END in old:
            raise ValueError("B markers already present at baseline")
        if strip_one_block(new) != old:
            failures.append("non-additive test delta: " + path)
        checked.append(path)
    for path in MODULE_FILES:
        old = test_modules(read(args.base, path))
        new = test_modules(read(args.tested, path))
        if not old:
            raise ValueError("no inherited cfg(test) modules: " + path)
        for name, content in old.items():
            if new.get(name) != content:
                failures.append("inherited test/observation module changed: " + path + "::" + name)
        expected_new = {"perf07b_tests"} if path.endswith("reader.rs") else {"perf07b_observation"}
        if new.keys() - old.keys() != expected_new:
            failures.append("unexpected new cfg(test) modules: " + path)
        checked.append(path)
    reader = MODULE_FILES[0]
    body_hashes = {}
    for rev in [args.red, args.tested]:
        text = read(rev, reader)
        start, end = function_span(text, "perf07b_r01_reuse_reads_no_positions")
        body_hashes[rev] = hashlib.sha256(text[start + 1:end].encode()).hexdigest()
    if len(set(body_hashes.values())) != 1:
        failures.append("R01 body changed after RED")
    print(json.dumps({"status": "PASS" if not failures else "STOP",
                      "base": args.base, "red": args.red, "tested": args.tested,
                      "checked_files": checked, "r01_body_sha256": body_hashes,
                      "failures": failures}, indent=2, sort_keys=True))
    return 0 if not failures else 3


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, ValueError, subprocess.CalledProcessError) as exc:
        print(json.dumps({"status": "STOP", "checker_error": str(exc)}))
        raise SystemExit(3)
