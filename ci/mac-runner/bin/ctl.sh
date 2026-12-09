#!/usr/bin/env bash
# Runs on the Mac: status | start | stop [--force] | restart [--force] | logs [-f]
# stop and restart refuse while a job runs; --force kills the job tree and frees the slot first.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source-path=SCRIPTDIR
# shellcheck source=lib.sh
. "$here/lib.sh"
validate_home

LOG_OUT="$CI_RUNNER_HOME/logs/agent.out.log"
LOG_ERR="$CI_RUNNER_HOME/logs/agent.err.log"
FORCE=no

usage() {
  die "usage: ctl.sh status | start | stop [--force] | restart [--force] | logs [-f]" \
    "run ctl.sh status to see the runner state" 2
}

need_macos() {
  if [ "$(uname)" != Darwin ]; then
    die "launchd is only available on macOS" "run this on the Mac that hosts the runner"
  fi
}

# refuse_if_busy: never cancels a job unless --force was given; with --force the job tree is killed
# and the heavy-build slot is removed before launchd is touched.
refuse_if_busy() {
  if ! job_running; then
    return 0
  fi
  if [ "$FORCE" != yes ]; then
    die "a job is running; nothing was stopped" \
      "wait for it to finish, or run ctl.sh stop --force (this kills the job)" 3
  fi
  kill_job
  rm -rf "$LOCK_DIR"
  log "heavy-build slot released"
  release_shared_slot
}

parse_force() {
  case "$1" in
    '') ;;
    --force) FORCE=yes ;;
    *) usage ;;
  esac
}

cmd_status() {
  local launchd_state version
  if [ "$(uname)" = Darwin ] && agent_loaded; then
    launchd_state="loaded"
  elif [ "$(uname)" = Darwin ]; then
    launchd_state="not loaded"
  else
    launchd_state="not on macOS"
  fi
  if job_running; then
    log "job:        running"
  else
    log "job:        idle"
  fi
  log "launchd:    $launchd_state"
  log "slot:       $(slot_state)"
  if [ -f "$SHARED_MARKER" ]; then
    log "shared slot: held ($(sed -n 's/^path=\([^ ]*\) .*/\1/p' "$SHARED_MARKER"))"
  fi
  if [ -d "$CI_RUNNER_HOME" ]; then
    log "free:       $(free_gb "$CI_RUNNER_HOME") GB"
    version="$(cat "$CI_RUNNER_HOME/runner.version" 2>/dev/null || printf 'unknown')"
    log "runner:     $version (installed version; the runner updates itself)"
    if registered; then
      log "registered: yes ($RUNNER_NAME)"
    else
      log "registered: no"
    fi
  else
    log "free:       n/a"
    log "runner:     not installed"
    log "registered: no"
    log "next: run ci/mac-runner/install.sh <mac-host> from your checkout"
  fi
}

cmd_logs() {
  if [ ! -d "$CI_RUNNER_HOME/logs" ]; then
    die "no runner logs yet" "run ci/mac-runner/install.sh <mac-host> from your checkout first" 1
  fi
  touch "$LOG_OUT" "$LOG_ERR"
  if [ "${1:-}" = -f ]; then
    exec tail -n 200 -f "$LOG_OUT" "$LOG_ERR"
  fi
  tail -n 200 "$LOG_OUT" "$LOG_ERR"
}

case "${1:-}" in
  status)
    cmd_status
    ;;
  start)
    need_macos
    bootstrap_agent
    launchctl kickstart "$GUI_DOMAIN/$AGENT_LABEL" >/dev/null 2>&1 || true
    log "runner started"
    ;;
  stop)
    parse_force "${2:-}"
    refuse_if_busy
    need_macos
    bootout_agent
    log "runner stopped"
    ;;
  restart)
    parse_force "${2:-}"
    refuse_if_busy
    need_macos
    bootout_agent
    bootstrap_agent
    log "runner restarted"
    ;;
  logs)
    cmd_logs "${2:-}"
    ;;
  *)
    usage
    ;;
esac
