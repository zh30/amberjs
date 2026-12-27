#!/usr/bin/env python3
"""Compare committed failure_table.md with a fresh run (ignore Generated timestamp)."""
from __future__ import annotations

import difflib
import sys


def table_body(path: str) -> str:
    lines = open(path, encoding="utf-8").read().splitlines()
    start = next(i for i, line in enumerate(lines) if line.startswith("| Package"))
    return "\n".join(lines[start:])


def main() -> int:
    committed, fresh = sys.argv[1], sys.argv[2]
    a, b = table_body(committed), table_body(fresh)
    if a == b:
        return 0
    diff = difflib.unified_diff(
        a.splitlines(),
        b.splitlines(),
        fromfile=committed,
        tofile=fresh,
        lineterm="",
    )
    sys.stdout.write("\n".join(diff) + "\n")
    return 1


if __name__ == "__main__":
    sys.exit(main())