#!/usr/bin/env bash
# Install pinned npm packages for the 39-package smoke workspace.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd)"
WORKSPACE="$ROOT/workspace"
MANIFEST="$ROOT/manifest.json"

if ! command -v npm >/dev/null 2>&1; then
  echo "npm is required for npm smoke tests" >&2
  exit 1
fi

if ! command -v python3 >/dev/null 2>&1; then
  echo "python3 is required to read manifest.json" >&2
  exit 1
fi

mkdir -p "$WORKSPACE"
python3 - "$MANIFEST" "$WORKSPACE/package.json" <<'PY'
import json
import sys

manifest_path, out_path = sys.argv[1], sys.argv[2]
with open(manifest_path, encoding="utf-8") as f:
    data = json.load(f)
deps = {p["name"]: p["version"] for p in data["packages"]}
pkg = {
    "name": "amber-npm-smoke-workspace",
    "private": True,
    "description": "Ephemeral install root for tests/npm_smoke (not published)",
    "dependencies": deps,
}
with open(out_path, "w", encoding="utf-8") as f:
    json.dump(pkg, f, indent=2)
    f.write("\n")
print(f"Wrote {out_path} with {len(deps)} dependencies")
PY

cd "$WORKSPACE"
# Fail fast on offline CI (same pattern as conformance framework install).
npm install --no-audit --no-fund --ignore-scripts --fetch-retries=0