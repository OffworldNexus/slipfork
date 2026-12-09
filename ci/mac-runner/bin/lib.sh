#!/usr/bin/env bash
# Shared helpers for the Mac runner scripts: the single owner of the slot lock, the job check,
# launchd and the registration record. Sourced, never executed. Every path derives from $HOME alone.
# bash 3.2 compatible (macOS system bash): no associative arrays, mapfile or case-folding.

CI_RUNNER_HOME="${HOME:?HOME must be set}/ci-runner"
RUNNER_DIR="$CI_RUNNER_HOME/runner"
LOCK_DIR="$CI_RUNNER_HOME/locks/heavy"
MARKER_FILE="$CI_RUNNER_HOME/.ci-runner-marker"
REGISTERED_FILE="$CI_RUNNER_HOME/.registered"
STAGE_DIR="$CI_RUNNER_HOME/.stage"
AGENT_LABEL="app.offworld-nexus.slipfork.ci-runner"
AGENT_PLIST="$HOME/Library/LaunchAgents/$AGENT_LABEL.plist"
GUI_DOMAIN="gui/$(id -u)"
REPO_URL="https://github.com/OffworldNexus/slipfork"
RUNNER_NAME="slipfork-mac"
RUNNER_LABELS="self-hosted,macOS,ARM64,slipfork-mac"
# Exported so the scripts that source this file can use the same values.
export CI_RUNNER_HOME RUNNER_DIR LOCK_DIR MARKER_FILE REGISTERED_FILE STAGE_DIR AGENT_LABEL AGENT_PLIST
export GUI_DOMAIN REPO_URL RUNNER_NAME RUNNER_LABELS

log() {
  printf '%s\n' "$*"
}

# die <message> <next-remedy> [exit-code]: one line, then one `next:` line, on stderr.
die() {
  printf '✗ %s\nnext: %s\n' "$1" "$2" >&2
  exit "${3:-1}"
}

# validate_home: HOME must be an absolute path made of plain characters, because it is spliced
# into the launchd plist and the runner environment.
validate_home() {
  case "$HOME" in
    /*) ;;
    *) die "HOME must be an absolute path" "run this as the Mac login user" ;;
  esac
  case "$HOME" in
    *[!A-Za-z0-9._/-]*) die "HOME has characters this installer does not accept" "use a home directory made of letters, digits and . _ / -" ;;
  esac
}

# pid_alive <pid>: true for a digits-only pid that exists and is not a zombie.
pid_alive() {
  case "${1:-}" in
    '' | *[!0-9]*) return 1 ;;
  esac
  kill -0 "$1" 2>/dev/null || return 1
  local state
  state="$(ps -o stat= -p "$1" 2>/dev/null | tr -d ' ' || true)"
  case "$state" in
    Z*) return 1 ;;
  esac
  return 0
}

# alive_of <newline-or-space separated pids>: prints the ones that are still alive.
alive_of() {
  local p
  for p in $1; do
    if pid_alive "$p"; then
      printf '%s\n' "$p"
    fi
  done
}

# lock_field <name>: the recorded value of one field of the heavy-build slot.
lock_field() {
  if [ -f "$LOCK_DIR/$1" ]; then
    cat "$LOCK_DIR/$1"
  fi
}

# path_mtime <path>: modification time in epoch seconds, on GNU (Linux) and BSD (macOS) stat alike.
path_mtime() {
  if stat -c %Y "$1" 2>/dev/null; then
    return 0
  fi
  stat -f %m "$1"
}

# dir_is_stale <lock-dir>: a lock with a pid is stale when that pid is gone. A lock with no pid is
# stale only when the directory is older than 15 s: a live hook creates it and writes pid right after.
dir_is_stale() {
  local dir="$1" holder now
  if [ -s "$dir/pid" ]; then
    holder="$(cat "$dir/pid")"
    ! pid_alive "$holder"
    return
  fi
  now="$(date +%s)"
  [ $((now - $(path_mtime "$dir"))) -gt 15 ]
}

# slot_state: prints `free`, `stale`, or `held by repo=<r> run=<id> age=<s>`.
slot_state() {
  local pid started age now
  if [ ! -d "$LOCK_DIR" ]; then
    printf 'free\n'
    return 0
  fi
  pid="$(lock_field pid)"
  if ! pid_alive "$pid"; then
    printf 'stale\n'
    return 0
  fi
  started="$(lock_field started)"
  now="$(date +%s)"
  age=0
  case "${started:-}" in
    '' | *[!0-9]*) ;;
    *) age=$((now - started)) ;;
  esac
  printf 'held by repo=%s run=%s age=%ss\n' "$(lock_field repo)" "$(lock_field run_id)" "$age"
}

# reclaim_slot: moves a stale lock aside under a unique name first, so two waiters can never
# delete each other's fresh lock; a lock that turns out fresh after all is put back.
reclaim_slot() {
  local parked="$LOCK_DIR.stale.$$.$RANDOM"
  if ! mv "$LOCK_DIR" "$parked" 2>/dev/null; then
    return 0
  fi
  if dir_is_stale "$parked"; then
    rm -rf "$parked"
    log "reclaiming stale heavy-build slot (its holder is gone)"
    return 0
  fi
  mv -n "$parked" "$LOCK_DIR" 2>/dev/null || log "a fresh heavy-build slot raced in; leaving it alone"
}

# take_slot <wait-secs> <owner-pid>: takes the heavy-build slot or dies after <wait-secs>.
take_slot() {
  local wait_secs="$1" owner="$2" waited=0 left step holder
  mkdir -p "$CI_RUNNER_HOME/locks"
  while ! mkdir "$LOCK_DIR" 2>/dev/null; do
    holder="$(lock_field pid)"
    if dir_is_stale "$LOCK_DIR"; then
      reclaim_slot
      continue
    fi
    if [ "$waited" -ge "$wait_secs" ]; then
      die "heavy-build slot still held by pid ${holder:-none} after ${wait_secs}s" \
        "wait for the other job to finish, or raise CI_RUNNER_LOCK_WAIT_SECS"
    fi
    left=$((wait_secs - waited))
    step=5
    if [ "$left" -lt 5 ]; then
      step=$left
    fi
    log "heavy-build slot held by pid ${holder:-none}; waiting ${step}s"
    sleep "$step"
    waited=$((waited + step))
  done
  printf '%s\n' "$owner" >"$LOCK_DIR/pid"
  printf '%s\n' "${GITHUB_REPOSITORY:-unknown}" >"$LOCK_DIR/repo"
  printf '%s\n' "${GITHUB_RUN_ID:-unknown}" >"$LOCK_DIR/run_id"
  date +%s >"$LOCK_DIR/started"
  log "heavy-build slot taken by pid $owner"
}

# release_slot <owner-pid>: removes the slot only when this owner holds it. Never fails.
release_slot() {
  if [ -d "$LOCK_DIR" ] && [ "$(lock_field pid)" = "$1" ]; then
    rm -rf "$LOCK_DIR" || true
    log "heavy-build slot released by pid $1"
  fi
  return 0
}

# job_pids: every running Runner.Worker of this runner and all of their descendants.
job_pids() {
  local worker
  for worker in $(pgrep -f "$RUNNER_DIR/bin/Runner.Worker" 2>/dev/null || true); do
    printf '%s\n' "$worker"
    descendant_pids "$worker"
  done
}

descendant_pids() {
  local child
  for child in $(pgrep -P "$1" 2>/dev/null || true); do
    printf '%s\n' "$child"
    descendant_pids "$child"
  done
}

# kill_job: TERM the job tree, KILL whatever survives 5 s later, and wait until none is left.
kill_job() {
  local pids survivors p
  pids="$(job_pids)"
  if [ -z "$pids" ]; then
    return 0
  fi
  log "stopping the running job (pids: $(printf '%s' "$pids" | tr '\n' ' '))"
  for p in $pids; do
    kill -TERM "$p" 2>/dev/null || true
  done
  for _ in 1 2 3 4 5; do
    if [ -z "$(alive_of "$pids")" ]; then
      return 0
    fi
    sleep 1
  done
  survivors="$(alive_of "$pids")"
  for p in $survivors; do
    kill -KILL "$p" 2>/dev/null || true
  done
  for _ in 1 2 3 4 5; do
    if [ -z "$(alive_of "$pids")" ]; then
      return 0
    fi
    sleep 1
  done
  die "could not stop the running job; pids still alive: $(alive_of "$pids" | tr '\n' ' ')" \
    "stop them by hand, then re-run"
}

# job_running: true when a Runner.Worker of this runner exists, or the slot is held by a live pid.
job_running() {
  if [ -n "$(job_pids | head -n 1)" ]; then
    return 0
  fi
  if [ -d "$LOCK_DIR" ] && pid_alive "$(lock_field pid)"; then
    return 0
  fi
  return 1
}

# guard_no_job: the one refusal every change goes through; re-checked before each step that mutates the Mac.
guard_no_job() {
  if job_running; then
    die "a job is running; nothing was changed" \
      "wait for it to finish, or stop it with ~/ci-runner/bin/ctl.sh stop --force" 3
  fi
}

# free_gb <path>: whole GB available on the volume that holds <path>.
free_gb() {
  df -Pk "$1" | awk 'NR == 2 { print int($4 / 1048576) }'
}

# expected_registration: the exact record written after a successful config.sh run.
# The real runner's .runner file does not store labels, so we keep our own record (never a token).
expected_registration() {
  printf 'url=%s\nname=%s\nlabels=%s\n' "$REPO_URL" "$RUNNER_NAME" "$RUNNER_LABELS"
}

# registered: true when config.sh ran for this exact url, name and labels and its .runner file exists.
registered() {
  [ -f "$RUNNER_DIR/.runner" ] && [ -f "$REGISTERED_FILE" ] && expected_registration | cmp -s - "$REGISTERED_FILE"
}

# agent_loaded: true when launchd knows the user agent in this login session.
agent_loaded() {
  [ "$(uname)" = Darwin ] && launchctl print "$GUI_DOMAIN/$AGENT_LABEL" >/dev/null 2>&1
}

bootout_agent() {
  if agent_loaded; then
    launchctl bootout "$GUI_DOMAIN/$AGENT_LABEL" || true
  fi
}

# bootstrap_agent: loads the user agent unless launchd already has it.
bootstrap_agent() {
  if [ ! -f "$AGENT_PLIST" ]; then
    die "launch agent is not installed: $AGENT_PLIST" "run ci/mac-runner/install.sh <mac-host> from the repository"
  fi
  if ! agent_loaded; then
    launchctl bootstrap "$GUI_DOMAIN" "$AGENT_PLIST"
  fi
}

# remove_stage: deletes the upload folder (never follows a symlink).
remove_stage() {
  if [ -L "$STAGE_DIR" ]; then
    die "$STAGE_DIR is a symlink; refusing to touch it" "delete the symlink by hand, then re-run"
  fi
  if [ -d "$STAGE_DIR" ]; then
    rm -rf "$STAGE_DIR"
  fi
}
