#!/usr/bin/env bash
# Runs ON the Mac (uninstall.sh uploads it). Stops the launch agent, removes its plist, deregisters
# the runner (best effort), and with --purge deletes ~/slipfork-ci-runner. Never cancels a running job.
# The removal token arrives as stdin line 1 and only reaches config.sh remove in its environment.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source-path=SCRIPTDIR
# shellcheck source=lib.sh
. "$here/lib.sh"
validate_home

PURGE=no
for arg in ${1+"$@"}; do
  case "$arg" in
    --purge) PURGE=yes ;;
    *) die "unknown option: $arg" "use --purge or no option" 2 ;;
  esac
done

TOKEN=""
IFS= read -r TOKEN || true

if job_running; then
  die "a job is running; nothing was removed" \
    "wait for it to finish, or stop it with ~/slipfork-ci-runner/bin/ctl.sh stop --force" 3
fi

bootout_agent
rm -f "$AGENT_PLIST"
log "launch agent stopped and removed"

if [ -f "$RUNNER_DIR/config.sh" ] && [ -n "$TOKEN" ]; then
  if (cd "$RUNNER_DIR" && ACTIONS_RUNNER_INPUT_TOKEN="$TOKEN" ./config.sh remove --unattended); then
    log "runner deregistered from GitHub"
  else
    printf '⚠ could not deregister the runner from GitHub; continuing\n' >&2
    printf '  next: delete the %s runner under repo Settings > Actions > Runners\n' "$RUNNER_NAME" >&2
  fi
else
  printf '⚠ runner not deregistered (no removal token or no runner files)\n' >&2
  printf '  next: delete the %s runner under repo Settings > Actions > Runners if it is listed\n' "$RUNNER_NAME" >&2
fi
TOKEN=""
# Forget our registration record either way: a later install registers again.
rm -f "$REGISTERED_FILE"

remove_stage

if [ "$PURGE" = yes ]; then
  if [ -L "$CI_RUNNER_HOME" ]; then
    die "$CI_RUNNER_HOME is a symlink; refusing to purge" "delete the symlink by hand if you are sure"
  fi
  if [ ! -d "$CI_RUNNER_HOME" ]; then
    log "nothing to purge: $CI_RUNNER_HOME does not exist"
    exit 0
  fi
  if [ ! -f "$MARKER_FILE" ] || [ -L "$MARKER_FILE" ]; then
    die "$CI_RUNNER_HOME has no ci-runner marker file; refusing to purge" \
      "check the folder by hand; only the install writes the marker" 3
  fi
  rm -rf -- "$CI_RUNNER_HOME"
  log "purged $CI_RUNNER_HOME"
else
  log "kept ~/slipfork-ci-runner (uninstall with --purge to delete it)"
fi
