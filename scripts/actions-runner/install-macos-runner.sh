#!/bin/bash
# Register this Mac as the zh30/amberjs self-hosted runner and start it
# as a per-user launch agent. Re-running refreshes the hook and PATH, and
# restarts the agent. It does not print the registration token.
#
# Requires: gh auth with repo scope, network, ~/ writable, python3.
# Runner binaries stay in ~/actions-runners/amberjs (outside this git checkout).

set -euo pipefail

VERSION="2.339.1"
SHA256="7858ee3f0b31047857e4d2a5ab1858ac57dc585152033cc3c806434376826962"
REPO="zh30/amberjs"
RUNNER_NAME="amber-macos"
RUNNER_DIR="${HOME}/actions-runners/amberjs"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"

if ! command -v gh >/dev/null 2>&1; then
  echo "gh is required (https://cli.github.com)" >&2
  exit 1
fi
if ! command -v python3 >/dev/null 2>&1; then
  echo "python3 is required by the job hook" >&2
  exit 1
fi

mkdir -p "${RUNNER_DIR}/hooks"

install_hook_and_env() {
  cp "${SCRIPT_DIR}/reject-untrusted-job.sh" "${RUNNER_DIR}/hooks/reject-untrusted-job.sh"
  chmod 755 "${RUNNER_DIR}/hooks/reject-untrusted-job.sh"
  # .env is read by the runner process, not by a shell. No export keyword.
  cat > "${RUNNER_DIR}/.env" <<EOF
ACTIONS_RUNNER_HOOK_JOB_STARTED=${RUNNER_DIR}/hooks/reject-untrusted-job.sh
PATH=/opt/homebrew/bin:/opt/homebrew/sbin:${HOME}/.cargo/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin
EOF
}

if [ ! -x "${RUNNER_DIR}/config.sh" ]; then
  tarball="${RUNNER_DIR}/actions-runner-osx-arm64-${VERSION}.tar.gz"
  url="https://github.com/actions/runner/releases/download/v${VERSION}/actions-runner-osx-arm64-${VERSION}.tar.gz"
  echo "Downloading ${url}"
  curl -fsSL --retry 5 --retry-all-errors --retry-delay 2 "${url}" -o "${tarball}"
  actual="$(shasum -a 256 "${tarball}" | awk '{print $1}')"
  if [ "${actual}" != "${SHA256}" ]; then
    echo "SHA-256 mismatch (got ${actual})" >&2
    exit 1
  fi
  tar -xzf "${tarball}" -C "${RUNNER_DIR}"
  rm -f "${tarball}"
fi

install_hook_and_env

if [ ! -f "${RUNNER_DIR}/.runner" ]; then
  echo "Requesting a one-hour registration token for ${REPO}"
  token="$(gh api -X POST "repos/${REPO}/actions/runners/registration-token" --jq .token)"
  if [ -z "${token}" ]; then
    echo "empty registration token" >&2
    exit 1
  fi
  (
    cd "${RUNNER_DIR}"
    ./config.sh \
      --unattended \
      --url "https://github.com/${REPO}" \
      --token "${token}" \
      --name "${RUNNER_NAME}" \
      --labels "${RUNNER_NAME}" \
      --work _work
  )
  unset token
fi

cd "${RUNNER_DIR}"
# svc.sh status exits 0 even when the agent is not installed.
if [ ! -f .service ]; then
  ./svc.sh install
fi
if ./svc.sh status 2>&1 | grep -q "Started:"; then
  ./svc.sh stop || true
fi
./svc.sh start
./svc.sh status
echo "Runner directory: ${RUNNER_DIR}"
