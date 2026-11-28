#!/usr/bin/env python3
"""PERF07B predecessor admission; read-only, standard library only."""
import argparse
import hashlib
import json
import re
import subprocess
from pathlib import Path

A_REVIEWED = "f7437954c87e070ffc5df15bbc4d80c826ace3e7"
ANCHORS = {'.github/workflows/ci.yml': 'e8aeae6a892c76a295c27541397c1a504c77c4e3',
 'AGENTS.md': '08fcd3dea6e4cd62bde52d597e0a6be7ddf4f39c',
 'Cargo.lock': 'a230eb28d692c543fd541e7a9eaa0980e678e40e',
 'Cargo.toml': '40bd37bd5314009eeb7b81f201f5ae0180be26f7',
 'crates/quervant-core/src/index/snapshot.rs': '65fef3bc9b66467580ee3f2e9c367a1bdaf8543e',
 'crates/quervant-core/src/search/execute.rs': 'dbc863219716475db21cbb9739bf52557c2e61c3',
 'crates/quervant-core/src/search/memory.rs': '001b69b98d94cb806b5993ccc0645d46df43b844',
 'crates/quervant-core/src/search/score.rs': '7c181a556dca5f69614c739a466478a7bee0b7da',
 'crates/quervant-core/src/search/unified.rs': '4fd2f2aef8aa606db6571a14f3238a02f28a931e',
 'crates/quervant-core/src/search/work.rs': 'e1f3b2ff06ad44ec27256dbc1d15939ce41e2532',
 'crates/quervant-core/src/segment/dictionary.rs': '0e04d73b7b18c3f356b1c472790710e0d153ab81',
 'crates/quervant-core/src/segment/format.rs': '296b7c5ca7d8211890667745956116ace8f4c6fe',
 'crates/quervant-core/src/segment/limits.rs': 'bf222b67e0675aadf6137642748d6b7f4c781328',
 'crates/quervant-core/src/segment/metadata.rs': '4e471b87bc79d7c91f45039775a11ad366a6e7f1',
 'crates/quervant-core/src/segment/postings.rs': '4a3abeeb921cb5ca8ecbbd93a2b71c49c4f3f538',
 'crates/quervant-core/src/segment/reader.rs': 'a4c16170ebf2402707a1e75598899698f948c140',
 'crates/quervant-core/tests/perf06_c2_physical.rs': '1b51044349e0457cdd55b68c3f15172c2ea1bada',
 'crates/quervant-core/tests/pr15g_b_rustfs.rs': 'a364e2a129a8bec3718f2e1fbcf2ed4f77510d72',
 'docs/ARCHITECTURE.md': '061844b4bec843f705b4bdfbbb34318b9703f9d1',
 'docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md': 'c871d370dc050fad9457bfa81a8421dbb846fbf2',
 'docs/TESTING.md': '91c8643eaa041b0cb475949bcefa7c074ae27fe3',
 'docs/architecture/VERIFIED_SEGMENT_READER_REUSE.md': '795d49671ce2e312c313f4dcbaf03a3a266f0d8b',
 'rust-toolchain.toml': '73cb934de4706a914c15e8db2a3c037ce75699d9'}
ALLOWED_BODIES = {
    "crates/quervant-core/src/segment/reader.rs": [
        "perf07a_r05_post_scan_finalize_refusal_no_rescan",
        "perf07a_r07_selection_order_and_singleton_boundary",
    ],
    "crates/quervant-core/src/search/unified.rs": [
        "perf07a_u02_projection_first_use_and_zero_metadata",
        "perf07a_u03_projection_selected_order_and_parity",
    ],
    "crates/quervant-core/tests/pr15g_b_rustfs.rs": [
        "perf07a_rf01_real_rustfs_multi_hit_cold_and_warm_projection",
    ],
}
PROTECTED_DOCS = {
    "docs/ARCHITECTURE.md",
    "docs/TESTING.md",
    "docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md",
}
RAW = re.compile(r'(?:br|cr|r)(#{0,255})"')
CHAR = re.compile(r"'(?:[^'\\\r\n]|\\(?:[nrt\\'\"0]|x[0-9A-Fa-f]{2}|u\{[0-9A-Fa-f_]+\}))'")


def git(root, *args):
    return subprocess.check_output(["git", "-C", str(root), *args])


def tree(root, rev):
    result = {}
    for entry in git(root, "ls-tree", "-rz", rev).split(b"\0"):
        if not entry:
            continue
        meta, path = entry.split(b"\t", 1)
        mode, kind, oid = meta.decode("ascii").split()
        result[path.decode("utf-8")] = (mode, kind, oid)
    return result


def matching_brace(text, start):
    if text[start] != "{":
        raise ValueError("opening brace expected")
    i, depth = start, 0
    while i < len(text):
        if text.startswith("//", i):
            end = text.find("\n", i + 2)
            i = len(text) if end < 0 else end + 1
            continue
        if text.startswith("/*", i):
            i += 2
            nested = 1
            while nested and i < len(text):
                if text.startswith("/*", i):
                    nested += 1
                    i += 2
                elif text.startswith("*/", i):
                    nested -= 1
                    i += 2
                else:
                    i += 1
            if nested:
                raise ValueError("unclosed block comment")
            continue
        raw = RAW.match(text, i)
        if raw:
            end_marker = '"' + raw.group(1)
            end = text.find(end_marker, raw.end())
            if end < 0:
                raise ValueError("unclosed raw string")
            i = end + len(end_marker)
            continue
        if text[i] == '"':
            i += 1
            while i < len(text):
                if text[i] == "\\":
                    i += 2
                elif text[i] == '"':
                    i += 1
                    break
                else:
                    i += 1
            else:
                raise ValueError("unclosed string")
            continue
        if text[i] == "'":
            char = CHAR.match(text, i)
            if char:
                i = char.end()
                continue
            # Otherwise this is a lifetime/label; braces still count normally.
        if text[i] == "{":
            depth += 1
        elif text[i] == "}":
            depth -= 1
            if depth == 0:
                return i
        i += 1
    raise ValueError("unclosed Rust body")


def function_span(text, name):
    pattern = re.compile(r"(?m)^[ \t]*fn " + re.escape(name) + r"\(\) \{")
    matches = list(pattern.finditer(text))
    if len(matches) != 1:
        raise ValueError(f"expected one exact header for {name}, found {len(matches)}")
    start = matches[0].end() - 1
    return start, matching_brace(text, start)


def masked(data, names):
    text = data.decode("utf-8")
    spans, hashes = [], {}
    for name in names:
        start, end = function_span(text, name)
        body = text[start + 1:end].encode("utf-8")
        hashes[name] = hashlib.sha256(body).hexdigest()
        spans.append((start, end, name))
    spans.sort()
    if any(left[1] >= right[0] for left, right in zip(spans, spans[1:])):
        raise ValueError("overlapping allowed bodies")
    for start, end, name in reversed(spans):
        text = text[:start + 1] + f"/*MASKED:{name}*/" + text[end:]
    return text.encode("utf-8"), hashes


def roadmap_basis(data):
    text = data.decode("utf-8")
    begin = "### B — Change the lifetime of positional validation\n"
    end = "### C — Complete the remaining reader-state work\n"
    if text.count(begin) != 1 or text.count(end) != 1:
        raise ValueError("roadmap B/C headings changed")
    start, stop = text.index(begin), text.index(end)
    if stop <= start:
        raise ValueError("roadmap B/C order changed")
    rows = [line for line in text.splitlines() if line.startswith("| **PERF-07-B** |")]
    if len(rows) != 1:
        raise ValueError("roadmap B dependency row changed/ambiguous")
    return text[start:stop], rows[0]



def admitted_a1_separator(path, source, source_blob, old_mask, new_mask):
    """A1-01: one reviewed LF deletion in a comparison copy, never source."""
    if path != "crates/quervant-core/src/search/unified.rs":
        return None
    expected_blob = "b60322503baa099ef333c9221a9577cd779f6322"
    expected_source = "1183590dd8bd6951c611ae4b48d89babc2237d1f099f30a84b562f35032d1b25"
    expected_old_mask = "d17778aeb6168527c123e94061b16355d44d2fb560a53295092ef2a0975ded2d"
    expected_new_mask = "b88e26fcbd6d52c3241f3fcdecafb917a6b3140982dadf104c884d3c376f1894"
    source_sha = hashlib.sha256(source).hexdigest()
    old_sha = hashlib.sha256(old_mask).hexdigest()
    new_sha = hashlib.sha256(new_mask).hexdigest()
    if (source_blob != expected_blob or len(source) != 768086 or
            source_sha != expected_source or old_sha != expected_old_mask or
            new_sha != expected_new_mask or len(old_mask) - len(new_mask) != 1):
        return None
    before = (
        "/*MASKED:perf07a_u03_projection_selected_order_and_parity*/}\n\n"
        "    // U04 — lazy corruption through the real projector precedes STORED.\n"
    ).encode("utf-8")
    after = before.replace(b"}\n\n", b"}\n", 1)
    if old_mask.count(before) != 1 or new_mask.count(after) != 1:
        return None
    if old_mask.replace(before, after, 1) != new_mask:
        return None
    return {
        "rule": "A1-01",
        "path": path,
        "source_blob": source_blob,
        "source_sha256": source_sha,
        "reviewed_masked_sha256": old_sha,
        "base_masked_sha256": new_sha,
        "removed_bytes": 1,
        "change": "one LF after masked U03 before the exact U04 comment",
        "source_modified": False,
    }


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("root")
    parser.add_argument("base", help="full admitted main commit ID")
    args = parser.parse_args()
    root = Path(args.root).resolve()
    if not re.fullmatch(r"[0-9a-f]{40}", args.base):
        raise SystemExit("BASE must be the recorded full commit SHA")
    base = git(root, "rev-parse", "--verify", args.base + "^{commit}").decode().strip()
    before, after = tree(root, A_REVIEWED), tree(root, base)
    failures, bodies, amendments = [], {}, []
    for path, oid in ANCHORS.items():
        if before.get(path, (None, None, None))[2] != oid:
            failures.append(f"authoring anchor mismatch: {path}")
    changed = sorted(path for path in before.keys() | after.keys()
                     if before.get(path) != after.get(path))
    for path in changed:
        old, new = before.get(path), after.get(path)
        if path in ALLOWED_BODIES:
            if old is None or new is None or old[:2] != new[:2]:
                failures.append(f"source type/mode/add/delete: {path}")
                continue
            old_source = git(root, "show", f"{A_REVIEWED}:{path}")
            new_source = git(root, "show", f"{base}:{path}")
            old_mask, old_hash = masked(old_source, ALLOWED_BODIES[path])
            new_mask, new_hash = masked(new_source, ALLOWED_BODIES[path])
            bodies[path] = {"reviewed": old_hash, "base": new_hash}
            if old_mask != new_mask:
                amendment = admitted_a1_separator(path, new_source, new[2], old_mask, new_mask)
                if amendment is None:
                    failures.append(f"source changed outside allowed bodies: {path}")
                else:
                    amendments.append(amendment)
        elif path in PROTECTED_DOCS or path.startswith("docs/architecture/"):
            failures.append(f"critical documentation changed: {path}")
        elif path.startswith("docs/"):
            if new is not None and new[0] not in {"100644", "100755"}:
                failures.append(f"unsupported documentation type: {path}")
        else:
            failures.append(f"unapproved path delta: {path}")
    roadmap = "docs/PERF_OPTIMIZATION_ROADMAP.md"
    if roadmap_basis(git(root, "show", f"{A_REVIEWED}:{roadmap}")) != roadmap_basis(git(root, "show", f"{base}:{roadmap}")):
        failures.append("roadmap B scope/dependency changed")
    result = {
        "status": "PASS" if not failures else "STOP",
        "reviewed": A_REVIEWED,
        "base": base,
        "reviewed_tree": git(root, "rev-parse", A_REVIEWED + "^{tree}").decode().strip(),
        "base_tree": git(root, "rev-parse", base + "^{tree}").decode().strip(),
        "changed_paths": changed,
        "allowed_body_hashes": bodies,
        "admission_amendments_applied": amendments,
        "failures": failures,
    }
    print(json.dumps(result, indent=2, sort_keys=True))
    return 0 if not failures else 3


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, ValueError, subprocess.CalledProcessError) as exc:
        print(json.dumps({"status": "STOP", "checker_error": str(exc)}, sort_keys=True))
        raise SystemExit(3)
