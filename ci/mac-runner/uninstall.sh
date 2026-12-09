#!/usr/bin/env bash
# Controller side: run on YOUR machine to remove the slipfork CI runner from a Mac over ssh.
#   ci/mac-runner/uninstall.sh <mac-host> [--purge] [--dry-run]
# Refuses while a job runs (never cancels one). Without --purge the ~/slipfork-ci-runner folder is kept.
set -euo pipefail

REPO_SLUG="OffworldNexus/slipfork"
TOTAL_STEPS=5
HERE="$(cd "$(dirname "$0")" && pwd)"

# Colour is decided per stream: stdout on -t 1, stderr on -t 2; NO_COLOR wins.
if [ -t 1 ] && [ -z "${NO_COLOR:-}" ]; then
  C_HEAD=$'\033[1m'
  C_OK=$'\033[32m'
  C_OUT_OFF=$'\033[0m'
else
  C_HEAD=""
  C_OK=""
  C_OUT_OFF=""
fi
if [ -t 2 ] && [ -z "${NO_COLOR:-}" ]; then
  C_ERR=$'\033[31m'
  C_WARN=$'\033[33m'
  C_ERR_OFF=$'\033[0m'
else
  C_ERR=""
  C_WARN=""
  C_ERR_OFF=""
fi

HOST=""
DRY_RUN=no
PURGE=no
TOKEN=""

usage() {
  printf 'usage: ci/mac-runner/uninstall.sh <mac-host> [--purge] [--dry-run]\n'
}

step() {
  printf '%s[%s/%s]%s %s\n' "$C_HEAD" "$1" "$TOTAL_STEPS" "$C_OUT_OFF" "$2"
}

ok() {
  printf '%s✓%s %s\n' "$C_OK" "$C_OUT_OFF" "$1"
}

warn() {
  printf '%s⚠%s %s\n' "$C_WARN" "$C_ERR_OFF" "$1" >&2
  printf 'next: %s\n' "$2" >&2
}

fail() {
  printf '%s✗%s %s\nnext: %s\n' "$C_ERR" "$C_ERR_OFF" "$1" "$2" >&2
  exit "${3:-1}"
}

# valid_host: plain host names, IPs and user@host. The first character must be alphanumeric,
# so a host can never be read as an ssh option.
valid_host() {
  case "$1" in
    *$'\n'*) return 1 ;;
  esac
  printf '%s' "$1" | grep -Eq '^[A-Za-z0-9][A-Za-z0-9._@:-]*$'
}

# purge_banner: printed before anything is touched on the Mac.
purge_banner() {
  printf '%s!!! PURGE: this deletes ALL of ~/slipfork-ci-runner on %s !!!%s\n' "$C_ERR" "$HOST" "$C_ERR_OFF" >&2
  printf '%s  - the runner and its registration files (runner/, .registered)%s\n' "$C_ERR" "$C_ERR_OFF" >&2
  printf '%s  - the runner'"'"'s _work folder, its logs and downloads%s\n' "$C_ERR" "$C_ERR_OFF" >&2
  printf '%s  - the pinned Rust toolchain (cargo/ and rustup/)%s\n' "$C_ERR" "$C_ERR_OFF" >&2
  printf '%sThis cannot be undone.%s\n' "$C_ERR" "$C_ERR_OFF" >&2
}

# ssh_mac <remote-command>: the only way this script talks to the Mac.
ssh_mac() {
  ssh -o BatchMode=yes -o ConnectTimeout=10 -- "$HOST" "$1"
}

print_plan() {
  printf 'Plan for %s (dry run: nothing is run, nothing is changed)\n' "$HOST"
  printf '[1/5] ssh -o BatchMode=yes -o ConnectTimeout=10 -- %s true   (must work without a prompt)\n' "$HOST"
  printf '[2/5] tar bin/ and templates/ over ssh into ~/slipfork-ci-runner/.stage/\n'
  printf "[3/5] ssh %s '\$HOME/slipfork-ci-runner/.stage/bin/setup-remote.sh check --skip rust,launchd' (refuses if job_running=yes)\n" "$HOST"
  printf '[4/5] gh api -X POST repos/%s/actions/runners/remove-token --jq .token (token travels as stdin line 1, never printed)\n' "$REPO_SLUG"
  printf "[5/5] ssh %s '\$HOME/slipfork-ci-runner/.stage/bin/teardown-remote.sh [--purge]': stop and remove the launch agent, deregister the runner, remove the .stage upload\n" "$HOST"
  if [ "$PURGE" = yes ]; then
    printf 'PURGE: would delete ALL of ~/slipfork-ci-runner (runner, _work, logs, its Rust toolchain)\n'
  else
    printf 'Kept: ~/slipfork-ci-runner (pass --purge to delete it)\n'
  fi
}

check_no_job() {
  step 1 "checking ssh to the Mac"
  if ! ssh -o BatchMode=yes -o ConnectTimeout=10 -- "$HOST" true; then
    fail "cannot ssh to $HOST without a password prompt" "load your key into ssh-agent and check: ssh -o BatchMode=yes -- $HOST true"
  fi
  ok "ssh works without a prompt"
}

upload_stage() {
  step 2 "uploading the teardown scripts to ~/slipfork-ci-runner/.stage"
  if ! tar -C "$HERE" -cf - bin templates |
    ssh -o BatchMode=yes -o ConnectTimeout=10 -- "$HOST" \
      'rm -rf -- "$HOME/slipfork-ci-runner/.stage" && mkdir -p -- "$HOME/slipfork-ci-runner/.stage" && tar -xf - -C "$HOME/slipfork-ci-runner/.stage"'; then
    fail "could not upload the teardown scripts to $HOST" "check the ssh connection and disk space on the Mac"
  fi
  ok "scripts uploaded"
}

check_job() {
  step 3 "checking that no job is running"
  local out key value job_running=""
  out="$(ssh_mac "\$HOME/slipfork-ci-runner/.stage/bin/setup-remote.sh check --skip rust,launchd")" ||
    fail "the Mac check failed (details above)" "fix the reported problem on the Mac, then re-run"
  while IFS='=' read -r key value; do
    if [ "$key" = job_running ]; then
      job_running="$value"
    fi
  done <<<"$out"
  case "$job_running" in
    yes) fail "a job is running; nothing was removed" "wait for the job to finish, or stop it with ~/slipfork-ci-runner/bin/ctl.sh stop --force" 3 ;;
    no) ok "no job is running" ;;
    *) fail "the Mac returned an unexpected check result" "run ~/slipfork-ci-runner/bin/ctl.sh status on the Mac" ;;
  esac
}

fetch_removal_token() {
  step 4 "fetching a removal token"
  TOKEN="$(gh api -X POST "repos/$REPO_SLUG/actions/runners/remove-token" --jq .token || true)"
  if [ -z "$TOKEN" ]; then
    warn "no removal token from GitHub; the runner cannot be deregistered by the script" \
      "delete the slipfork-mac runner under repo Settings > Actions > Runners"
  else
    ok "removal token received (not printed)"
  fi
}

run_teardown() {
  step 5 "removing the runner from the Mac"
  local flag=""
  if [ "$PURGE" = yes ]; then
    flag="--purge"
  fi
  if ! printf '%s\n' "$TOKEN" | ssh_mac "\$HOME/slipfork-ci-runner/.stage/bin/teardown-remote.sh $flag"; then
    TOKEN=""
    fail "the Mac teardown failed (details above)" "fix the reported problem, then re-run uninstall.sh"
  fi
  TOKEN=""
  ok "runner removed from the Mac"
}

main() {
  local arg
  for arg in ${1+"$@"}; do
    case "$arg" in
      --purge) PURGE=yes ;;
      --dry-run) DRY_RUN=yes ;;
      --) ;;
      -h | --help)
        usage
        exit 0
        ;;
      -*) fail "unknown option: $arg" "usage: ci/mac-runner/uninstall.sh <mac-host> [--purge] [--dry-run]" 2 ;;
      *)
        if [ -n "$HOST" ]; then
          fail "more than one host given" "usage: ci/mac-runner/uninstall.sh <mac-host> [--purge] [--dry-run]" 2
        fi
        HOST="$arg"
        ;;
    esac
  done
  if [ -z "$HOST" ]; then
    fail "no Mac host given" "usage: ci/mac-runner/uninstall.sh <mac-host> [--purge] [--dry-run]" 2
  fi
  if ! valid_host "$HOST"; then
    fail "the Mac host name is not valid" "use a plain host name or user@host (letters, digits and . _ @ : -)" 2
  fi

  if [ "$DRY_RUN" = yes ]; then
    print_plan
    exit 0
  fi

  if [ "$PURGE" = yes ]; then
    purge_banner
  fi
  check_no_job
  upload_stage
  check_job
  fetch_removal_token
  run_teardown
  printf 'Done. The repo runner list may still show slipfork-mac until GitHub catches up; check Settings > Actions > Runners.\n'
}

main ${1+"$@"}
