#!/usr/bin/env bash
# Shared helpers for the Mac runner scripts: the single owner of the slot lock, the job check,
# launchd and the registration record. Sourced, never executed. Every path derives from $HOME alone.
# bash 3.2 compatible (macOS system bash): no associative arrays, mapfile or case-folding.

CI_RUNNER_HOME="${HOME:?HOME must be set}/slipfork-ci-runner"
RUNNER_DIR="$CI_RUNNER_HOME/runner"
LOCK_DIR="$CI_RUNNER_HOME/locks/heavy"
SHARED_MARKER="$CI_RUNNER_HOME/locks/shared-held"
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
export CI_RUNNER_HOME RUNNER_DIR LOCK_DIR SHARED_MARKER MARKER_FILE REGISTERED_FILE STAGE_DIR AGENT_LABEL AGENT_PLIST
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

# inode_of <path>: the inode number, on GNU (Linux) and BSD (macOS) stat alike.
inode_of() {
  if stat -c %i "$1" 2>/dev/null; then
    return 0
  fi
  stat -f %i "$1"
}

# shared_slot_path_ok <path>: an absolute path of plain characters, with no `..` segment.
shared_slot_path_ok() {
  case "$1" in
    /*) ;;
    *) return 1 ;;
  esac
  case "$1" in
    *[!A-Za-z0-9._/-]* | *..*) return 1 ;;
  esac
  return 0
}

# shared_slot_holder <dir>: what the other tool recorded in its slot, for the waiting message.
shared_slot_holder() {
  sed -n 's/^holder=//p' "$1/info" 2>/dev/null | head -n 1
}

# release_shared_slot: gives back the shared slot, only when its directory is still the very one
# this runner created (same inode as in our marker). Never fails.
release_shared_slot() {
  local path held
  if [ ! -f "$SHARED_MARKER" ]; then
    return 0
  fi
  path="$(sed -n 's/^path=\([^ ]*\) .*/\1/p' "$SHARED_MARKER")"
  held="$(sed -n 's/.*inode=\([0-9]*\).*/\1/p' "$SHARED_MARKER")"
  rm -f "$SHARED_MARKER"
  if [ -n "$path" ] && [ -n "$held" ] && shared_slot_path_ok "$path" && [ -d "$path" ] &&
    [ "$(inode_of "$path")" = "$held" ]; then
    rm -f "$path/info"
    if rmdir "$path" 2>/dev/null; then
      log "shared heavy-build slot released: $path"
    else
      log "could not remove the shared slot $path; left alone"
    fi
  else
    log "shared slot $path is not the one this runner took; left alone"
  fi
  return 0
}

# take_shared_slot <wait-secs> <owner-pid>: when CI_RUNNER_SHARED_SLOT names a directory, also takes it with
# mkdir. Another tool on the Mac uses that directory to cap heavy builds, so both then wait for each other.
# On a timeout our own slot is given back too. A marker left by a job that never finished is released first.
take_shared_slot() {
  local slot="${CI_RUNNER_SHARED_SLOT:-}" wait_secs="$1" owner="$2" waited=0 left step
  if [ -z "$slot" ]; then
    return 0
  fi
  if ! shared_slot_path_ok "$slot"; then
    release_slot "$owner"
    die "CI_RUNNER_SHARED_SLOT must be an absolute path of letters, digits, . _ - and /" \
      "fix it in ~/slipfork-ci-runner/runner/.env, or re-run install.sh without it"
  fi
  release_shared_slot
  while ! mkdir "$slot" 2>/dev/null; do
    if [ "$waited" -ge "$wait_secs" ]; then
      release_slot "$owner"
      die "shared heavy-build slot $slot still held after ${wait_secs}s" \
        "wait for the other build to finish, or raise CI_RUNNER_LOCK_WAIT_SECS"
    fi
    left=$((wait_secs - waited))
    step=5
    if [ "$left" -lt 5 ]; then
      step=$left
    fi
    log "shared heavy-build slot $slot held ($(shared_slot_holder "$slot")); waiting ${step}s"
    sleep "$step"
    waited=$((waited + step))
  done
  if ! printf 'path=%s inode=%s run=%s at=%s\n' "$slot" "$(inode_of "$slot")" "${GITHUB_RUN_ID:-unknown}" "$(date +%s)" >"$SHARED_MARKER"; then
    rmdir "$slot" 2>/dev/null || true
    release_slot "$owner"
    die "cannot write $SHARED_MARKER; the shared slot was given back" "check the disk space on the Mac"
  fi
  # Same fields as the other tool's own slots, so its status listing shows who holds this one.
  printf 'holder=slipfork-mac run=%s repo=%s\npurpose=ci job\nat=%s\npid=%s host=%s\n' \
    "${GITHUB_RUN_ID:-unknown}" "${GITHUB_REPOSITORY:-unknown}" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$owner" \
    "$(hostname -s 2>/dev/null || echo mac)" >"$slot/info" || true
  log "shared heavy-build slot taken: $slot"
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
      "wait for it to finish, or stop it with ~/slipfork-ci-runner/bin/ctl.sh stop --force" 3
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
