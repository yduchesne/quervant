#!/usr/bin/env python3
"""Inject one test-only lock regression into a disposable source copy.

Never invoke against the implementation checkout. The parent plan owns source
copy/worktree creation and its exact source identity, compile command, and cleanup.
"""

import argparse
from pathlib import Path


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--repository", required=True, type=Path)
    parser.add_argument("--implementation-repository", required=True, type=Path)
    parser.add_argument("--case", required=True, type=int, choices=(1, 2))
    args = parser.parse_args()
    repository = args.repository.resolve(strict=True)
    implementation = args.implementation_repository.resolve(strict=True)
    if repository == implementation:
        raise SystemExit("REFUSED: control must use a disposable source copy")
    path = repository / "crates/quervant-core/src/segment/reader.rs"
    text = path.read_text()
    start_marker = "    fn perf07b_r12_contention_poison_and_unwind_release() {"
    end_marker = "    /// The four §8.3 tiny fixtures with their fixed byte guards."
    if text.count(start_marker) != 1 or text.count(end_marker) != 1:
        raise SystemExit("STOP: R12 source anchors are not unique")
    start = text.index(start_marker)
    end = text.index(end_marker, start)
    body = text[start:end]
    if "F1 SCRATCH CONTROL" in body:
        raise SystemExit("REFUSED: control source already contains an injected fault")
    case_marker = (
        "        // Case 1: Empty held while a worker converts and drains."
        if args.case == 1
        else "        // Case 2: Ready held while a worker drains."
    )
    next_marker = (
        "        // Case 2: Ready held while a worker drains."
        if args.case == 1
        else "        // Case 3: poison a ready cache."
    )
    if body.count(case_marker) != 1 or body.count(next_marker) != 1:
        raise SystemExit("STOP: R12 contention-case anchors are not unique")
    case_start = body.index(case_marker)
    case_end = body.index(next_marker, case_start)
    case = body[case_start:case_end]
    variable = "reader" if args.case == 1 else "worker_reader"
    anchor = f"                    let got = drain_doc_freq(&{variable});"
    if case.count(anchor) != 1:
        raise SystemExit("STOP: worker drain anchor is not unique")
    injection = (
        f"                    // F1 SCRATCH CONTROL {args.case}: intentional blocking lock.\n"
        f"                    {variable}.shared.postings_validation.hold_lock(|| ());\n"
    )
    replacement = case.replace(anchor, injection + anchor, 1)
    mutated_body = body[:case_start] + replacement + body[case_end:]
    path.write_text(text[:start] + mutated_body + text[end:])
    print(f"Injected only R12 case {args.case} test-only blocking control into {path}")


if __name__ == "__main__":
    main()
