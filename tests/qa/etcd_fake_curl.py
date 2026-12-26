#!/usr/bin/env python3
"""Synthetic bounded download stream for installer tests.

Emits a valid pinned-size gzip tar containing the two executable members as a
first gzip member, followed by a valid stored-block zero gzip member tuned to
the exact pinned archive size.  This avoids slow trailing-garbage scanning in
the real bounded installer helper.  Test-only helper; never used by production
runners.
"""
from __future__ import annotations

import io
import os
import tarfile
import zlib

ARCHIVE_SIZE = 25_282_039


def _stored_zeros_size(count: int) -> int:
    blocks = (count + 65_534) // 65_535 if count else 0
    return count + 23 + 5 * blocks


def main() -> int:
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w:gz") as archive:
        for name, body in (
            (
                "etcd-v3.6.17-linux-amd64/etcd",
                b'#!/bin/sh\nif [ "$1" = "--version" ]; then echo "etcd Version: 3.6.17"; fi\n',
            ),
            (
                "etcd-v3.6.17-linux-amd64/etcdctl",
                b'#!/bin/sh\nif [ "$1" = "version" ]; then echo "etcdctl version: 3.6.17"; fi\n',
            ),
        ):
            info = tarfile.TarInfo(name)
            info.size = len(body)
            info.mode = 0o755
            archive.addfile(info, io.BytesIO(body))
    first = raw.getvalue()
    os.write(1, first)
    residual = ARCHIVE_SIZE - len(first)

    def build_zeros(count: int) -> bytes:
        compressor = zlib.compressobj(level=0, wbits=16 + zlib.MAX_WBITS)
        chunks: list[bytes] = []
        zero_chunk = b"\0" * 65_535
        remaining = count
        while remaining > 0:
            piece = zero_chunk if remaining >= len(zero_chunk) else zero_chunk[:remaining]
            output = compressor.compress(piece)
            if output:
                chunks.append(output)
            remaining -= len(piece)
        tail = compressor.flush()
        if tail:
            chunks.append(tail)
        return b"".join(chunks)

    count = max(0, residual - 23)
    second = build_zeros(count)
    for _ in range(8):
        size = len(first) + len(second)
        if size == ARCHIVE_SIZE:
            break
        delta = ARCHIVE_SIZE - size
        new_count = count + delta
        if new_count < 0:
            break
        count = new_count
        second = build_zeros(count)
    os.write(1, second)
    written = len(first) + len(second)
    return 0 if written <= ARCHIVE_SIZE else 1


if __name__ == "__main__":
    raise SystemExit(main())
