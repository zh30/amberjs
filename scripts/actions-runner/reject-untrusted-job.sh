#!/bin/bash
# Pre-job hook for the self-hosted macOS runner (ACTIONS_RUNNER_HOOK_JOB_STARTED).
#
# GitHub evaluates workflow `if:` on the server, but a fork pull request can
# replace the workflow file and request this runner anyway. This script runs
# on the machine, before checkout, and the workflow cannot disable it.
# A non-zero exit fails the job and skips every step.
#
# The copy that actually runs lives next to the runner application
# (~/actions-runners/amberjs/hooks). install-macos-runner.sh refreshes it
# from this file. Do not symlink it into the git checkout: a job could replace it.

set -euo pipefail

repo="${GITHUB_REPOSITORY:-}"
event="${GITHUB_EVENT_NAME:-}"

if [ "$repo" != "zh30/amberjs" ]; then
  echo "refusing job: repository is '${repo}', expected zh30/amberjs" >&2
  exit 1
fi

case "$event" in
  pull_request | pull_request_target | pull_request_review | pull_request_review_comment | workflow_run)
    ;;
  *)
    exit 0
    ;;
esac

if [ "$event" = "pull_request_target" ]; then
  echo "refusing job: pull_request_target is not allowed on this runner" >&2
  exit 1
fi

payload="${GITHUB_EVENT_PATH:-}"
if [ -z "$payload" ] || [ ! -f "$payload" ]; then
  echo "refusing job: ${event} has no event payload" >&2
  exit 1
fi

python3 - "$payload" "$event" <<'PY'
import json
import sys

path, event = sys.argv[1], sys.argv[2]
allowed = "zh30/amberjs"

with open(path, encoding="utf-8") as fh:
    data = json.load(fh)

def full_name(repo):
    if not isinstance(repo, dict):
        return None
    name = repo.get("full_name")
    return name if isinstance(name, str) and name else None

if event == "workflow_run":
    head = full_name((data.get("workflow_run") or {}).get("head_repository"))
    if head != allowed:
        sys.exit(f"refusing workflow_run from {head!r}")
    sys.exit(0)

pull = data.get("pull_request") or {}
head = full_name((pull.get("head") or {}).get("repo"))
if head != allowed:
    sys.exit(f"refusing {event} from head repo {head!r}")
PY
