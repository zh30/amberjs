#!/usr/bin/env python3
"""Run npm smoke scripts with Node and Amber; emit failure_table.md to NPM_SMOKE_GEN."""
from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parent
REPO = Path(os.environ.get("REPO_ROOT", ROOT.parent.parent)).resolve()
WORKSPACE = ROOT / "workspace"
SCRIPTS = ROOT / "scripts"
SMOKE_RUN = WORKSPACE / "_smoke"
MANIFEST = ROOT / "manifest.json"
OUT = Path(os.environ["NPM_SMOKE_GEN"])
TIMEOUT_SEC = 30

if os.environ.get("AMBER_BIN"):
    amber_cmd = [os.environ["AMBER_BIN"]]
else:
    amber_cmd = ["cargo", "run", "--manifest-path", str(REPO / "Cargo.toml"), "--quiet", "--"]


def run_cmd(argv: list[str]) -> tuple[int, str, str]:
    try:
        proc = subprocess.run(
            argv,
            cwd=WORKSPACE,
            capture_output=True,
            text=True,
            timeout=TIMEOUT_SEC,
        )
        return proc.returncode, proc.stdout, proc.stderr
    except subprocess.TimeoutExpired as exc:
        out = exc.stdout or ""
        err = (exc.stderr or "") + f"\nTIMEOUT after {TIMEOUT_SEC}s"
        return 124, out, err


def normalize(stdout: str, mode: str) -> str:
    text = stdout.rstrip("\n")
    if mode == "sorted_lines":
        lines = [ln for ln in text.splitlines() if ln.strip()]
        return "\n".join(sorted(lines))
    return text


def classify(
    compare: str,
    node_rc: int,
    amber_rc: int,
    node_out: str,
    amber_out: str,
) -> tuple[str, str]:
    if compare == "exempt_node_fail" and node_rc != 0:
        return "EXEMPT", f"node exit {node_rc}"
    if node_rc != amber_rc:
        return "FAIL", f"exit node={node_rc} amber={amber_rc}"
    if normalize(node_out, compare) != normalize(amber_out, compare):
        snippet = (amber_out or "").strip().replace("\n", "\\n")[:120]
        return "FAIL", f"stdout mismatch (amber={snippet!r})"
    return "PASS", ""


def main() -> int:
    with MANIFEST.open(encoding="utf-8") as f:
        manifest = json.load(f)
    rows: list[tuple[str, str, str, str]] = []
    counts = {"PASS": 0, "FAIL": 0, "EXEMPT": 0, "ERROR": 0}
    SMOKE_RUN.mkdir(parents=True, exist_ok=True)

    for entry in manifest["packages"]:
        name = entry["name"]
        version = entry["version"]
        script = entry["script"]
        compare = entry.get("compare", "strict")
        script_path = SCRIPTS / script
        if not script_path.is_file():
            rows.append((name, version, "ERROR", "missing smoke script"))
            counts["ERROR"] += 1
            continue

        smoke_copy = SMOKE_RUN / script
        shutil.copy2(script_path, smoke_copy)
        node_argv = ["node", str(smoke_copy)]
        amber_argv = [*amber_cmd, "run", str(smoke_copy)]
        node_rc, node_out, node_err = run_cmd(node_argv)
        amber_rc, amber_out, amber_err = run_cmd(amber_argv)

        if node_rc != 0 and compare != "exempt_node_fail":
            note = f"node exit {node_rc}: {(node_err or node_out).strip().splitlines()[-1][:80]}"
            rows.append((name, version, "FAIL", note))
            counts["FAIL"] += 1
            continue

        status, note = classify(compare, node_rc, amber_rc, node_out, amber_out)
        if status == "FAIL" and not note and amber_err.strip():
            note = amber_err.strip().splitlines()[-1][:120]
        rows.append((name, version, status, note))
        counts[status] += 1

    sha = (
        subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=REPO, text=True).strip()
        if (REPO / ".git").is_dir()
        else "unknown"
    )
    stamp = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    total = len(manifest["packages"])

    lines = [
        "# npm ecosystem smoke (39 packages)",
        "",
        "V1 wave 3 sample (**npm-01** / decision D4): pinned third-party packages installed under",
        "`tests/npm_smoke/workspace/`, smoke scripts in `tests/npm_smoke/scripts/`, compared with",
        "Node 22 reference output. This table is **not** the Node conformance scorecard gate",
        "(`tests/conformance/` remains PASS ≥ 55, 0 FAIL, 0 SKIP).",
        "",
        f"Generated: {stamp} (UTC) · git `{sha[:12]}` · runner `tests/npm_smoke/run_npm_smoke.sh`",
        "",
        f"Summary: **{counts['PASS']} PASS**, **{counts['FAIL']} FAIL**, **{counts['EXEMPT']} EXEMPT**, **{counts['ERROR']} ERROR** (total {total}).",
        "",
        "| Package | Version | Status | Notes |",
        "| --- | --- | --- | --- |",
    ]
    for name, version, status, note in rows:
        note_cell = note.replace("|", "\\|")
        lines.append(f"| {name} | {version} | {status} | {note_cell} |")
    lines.append("")

    OUT.write_text("\n".join(lines), encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())