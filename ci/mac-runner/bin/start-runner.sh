#!/usr/bin/env bash
# What launchd runs: load the runner environment, then hand over to the runner's own run.sh.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source-path=SCRIPTDIR
# shellcheck source=lib.sh
. "$here/lib.sh"
validate_home

if [ ! -f "$RUNNER_DIR/.env" ]; then
  die "runner environment file is missing: $RUNNER_DIR/.env" \
    "re-run ci/mac-runner/install.sh <mac-host> from the repository"
fi
set -a
# shellcheck source=/dev/null
. "$RUNNER_DIR/.env"
set +a
# A runner that died during a job may have left the shared slot behind: no job runs yet, so give it back.
if ! job_running; then
  release_shared_slot
fi
cd "$RUNNER_DIR"
exec "$RUNNER_DIR/run.sh"
