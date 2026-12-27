#!/usr/bin/env bash
# Compare Amber vs Node smoke output for the pinned 39-package npm sample.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$ROOT/../.." && pwd)"
MANIFEST="$ROOT/manifest.json"
TABLE="$ROOT/failure_table.md"
MODE=run

while [[ $# -gt 0 ]]; do
  case "$1" in
    --check) MODE=check; shift ;;
    --write) MODE=write; shift ;;
    --self-test) MODE=self-test; shift ;;
    *)
      echo "Unknown arg: $1" >&2
      exit 2
      ;;
  esac
done

if [[ "$MODE" == "self-test" ]]; then
  count="$(python3 -c 'import json; print(len(json.load(open("'"$MANIFEST"'"))["packages"]))')"
  [[ "$count" -eq 39 ]] || {
    echo "expected 39 packages, got $count" >&2
    exit 1
  }
  echo "npm smoke self-test ok ($count packages)"
  exit 0
fi

if [[ -n "${AMBER_BIN:-}" ]]; then
  export AMBER_BIN
elif [[ -x "$REPO/target/release/amber" ]]; then
  export AMBER_BIN="$REPO/target/release/amber"
elif [[ -x "$REPO/target/debug/amber" ]]; then
  export AMBER_BIN="$REPO/target/debug/amber"
else
  unset AMBER_BIN
fi

export REPO_ROOT="$REPO"

if ! command -v node >/dev/null 2>&1; then
  echo "node is required" >&2
  exit 1
fi

if ! "$ROOT/install_deps.sh"; then
  echo "npm install failed; see install_deps.sh" >&2
  exit 1
fi

GEN="$(mktemp)"
export NPM_SMOKE_GEN="$GEN"
python3 "$ROOT/render_failure_table.py"

case "$MODE" in
  write)
    mv "$GEN" "$TABLE"
    echo "Wrote $TABLE"
    ;;
  check)
    if [[ ! -f "$TABLE" ]]; then
      echo "Missing $TABLE (run with --write first)" >&2
      exit 1
    fi
    if ! python3 "$ROOT/compare_failure_table.py" "$TABLE" "$GEN"; then
      echo "failure_table.md rows are stale; run ./tests/npm_smoke/run_npm_smoke.sh --write" >&2
      exit 1
    fi
    echo "failure_table.md matches current smoke results"
    ;;
  run)
    cat "$GEN"
    ;;
esac

rm -f "$GEN"