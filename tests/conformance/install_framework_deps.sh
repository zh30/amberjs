#!/usr/bin/env bash
# Install the pinned packages that the express / fastify / hono / commander / yargs smokes load
# from benchmarks/idle_memory/node_modules (gitignored). No-op when they already match.
# These pins are the only copy: CI and run_conformance.sh both call this script.
set -euo pipefail

PREFIX="$(cd "$(dirname "$0")/../.." && pwd)/benchmarks/idle_memory"
PINS=(express@5.2.1 fastify@5.12.3 hono@4.13.5 @hono/node-server@2.1.1 commander@15.1.0 yargs@18.2.1)

pins_installed() {
  local pin manifest
  for pin in "${PINS[@]}"; do
    manifest="$PREFIX/node_modules/${pin%@*}/package.json"
    grep -qF "\"version\": \"${pin##*@}\"" "$manifest" 2>/dev/null || return 1
  done
}

if pins_installed; then
  exit 0
fi

echo "Installing conformance framework packages: ${PINS[*]}"
# --no-save keeps benchmarks/idle_memory/package.json unchanged.
npm install --prefix "$PREFIX" --no-save --no-audit --no-fund --ignore-scripts "${PINS[@]}"
