#!/usr/bin/env bash
# ACTIONS_RUNNER_HOOK_JOB_COMPLETED: release the heavy-build slot only when this job holds it.
# Never fails the job: always exits 0.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source-path=SCRIPTDIR
# shellcheck source=lib.sh
. "$here/lib.sh" || exit 0
(validate_home) || exit 0
release_slot "$PPID"
release_shared_slot
exit 0
