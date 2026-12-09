#!/usr/bin/env bash
# ACTIONS_RUNNER_HOOK_JOB_STARTED: fail the job when the volume is too full, then take the
# heavy-build slot so only one job compiles at a time. Stale slots are reclaimed by lib.sh.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source-path=SCRIPTDIR
# shellcheck source=lib.sh
. "$here/lib.sh"
validate_home

min_gb="${CI_RUNNER_MIN_FREE_GB:-10}"
wait_secs="${CI_RUNNER_LOCK_WAIT_SECS:-600}"
case "$min_gb" in
  '' | *[!0-9]*) die "CI_RUNNER_MIN_FREE_GB must be a whole number" "fix ~/slipfork-ci-runner/runner/.env, then re-run the job" ;;
esac
case "$wait_secs" in
  '' | *[!0-9]*) die "CI_RUNNER_LOCK_WAIT_SECS must be a whole number" "fix ~/slipfork-ci-runner/runner/.env, then re-run the job" ;;
esac

mkdir -p "$CI_RUNNER_HOME"
gb="$(free_gb "$CI_RUNNER_HOME")"
if [ "$gb" -lt "$min_gb" ]; then
  die "only ${gb} GB free on the runner volume (CI_RUNNER_MIN_FREE_GB=${min_gb})" \
    "free disk space on the Mac (cargo clean, empty the Trash), then re-run the job"
fi

take_slot "$wait_secs" "$PPID"
take_shared_slot "$wait_secs" "$PPID"
log "runner volume has ${gb} GB free"
