#!/usr/bin/env bash
# Controller side: run on YOUR machine to install the slipfork CI runner on a Mac over ssh.
#   ci/mac-runner/install.sh <mac-host> [--dry-run]
# Touches only ~/slipfork-ci-runner and ~/Library/LaunchAgents/app.offworld-nexus.slipfork.ci-runner.plist on the Mac.
# The GitHub registration token never appears in argv, on screen, or in a file: it is piped as stdin line 1.
set -euo pipefail

REPO_SLUG="OffworldNexus/slipfork"
RUNNER_RELEASE_PATH="repos/actions/runner/releases/latest"
HERE="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$HERE/../.." && pwd)"
TOTAL_STEPS=9
REGISTRATION_PLACEHOLDER="<registration token: from gh, via env, never printed>"

# Colour is decided per stream: stdout (steps, ok lines) on -t 1, stderr (failures) on -t 2; NO_COLOR wins.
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
  C_ERR_OFF=$'\033[0m'
else
  C_ERR=""
  C_ERR_OFF=""
fi

HOST=""
DRY_RUN=no
TOOLCHAIN=""
RUNNER_VERSION=""
RUNNER_URL=""
RUNNER_SHA=""
NEEDS_CHANGE=""
NEEDS_REGISTER=""
JOB_RUNNING=""
MISSING_TOOLS=""
TOKEN=""
# Optional: a directory another tool on the Mac uses as a heavy-build slot. The runner then takes it too
# (mkdir) around every job. Passed to the Mac as --shared-slot and recorded in the runner's .env.
SHARED_SLOT="${CI_RUNNER_SHARED_SLOT:-}"
SHARED_ARG=""

usage() {
  printf 'usage: ci/mac-runner/install.sh <mac-host> [--dry-run]\n'
}

step() {
  printf '%s[%s/%s]%s %s\n' "$C_HEAD" "$1" "$TOTAL_STEPS" "$C_OUT_OFF" "$2"
}

ok() {
  printf '%s✓%s %s\n' "$C_OK" "$C_OUT_OFF" "$1"
}

fail() {
  printf '%s✗%s %s\nnext: %s\n' "$C_ERR" "$C_ERR_OFF" "$1" "$2" >&2
  exit "${3:-1}"
}

# valid_host: plain host names, IPs and user@host. The first character must be alphanumeric,
# so a host can never be read as an ssh option (ssh option injection).
valid_host() {
  case "$1" in
    *$'\n'*) return 1 ;;
  esac
  printf '%s' "$1" | grep -Eq '^[A-Za-z0-9][A-Za-z0-9._@:-]*$'
}

# ssh_mac <remote-command>: the only way this script talks to the Mac.
ssh_mac() {
  ssh -o BatchMode=yes -o ConnectTimeout=10 -- "$HOST" "$1"
}

read_toolchain() {
  if [ ! -f "$REPO_ROOT/rust-toolchain.toml" ]; then
    fail "rust-toolchain.toml not found at $REPO_ROOT" "run install.sh from a complete checkout of the repository"
  fi
  TOOLCHAIN="$(awk -F'"' '/^channel[[:space:]]*=/ { print $2; exit }' "$REPO_ROOT/rust-toolchain.toml")"
  if ! printf '%s' "$TOOLCHAIN" | grep -Eq '^[0-9]+\.[0-9]+(\.[0-9]+)?$'; then
    fail "rust-toolchain.toml has no pinned channel version" 'pin channel = "<version>" in rust-toolchain.toml'
  fi
}

print_plan() {
  printf 'Plan for %s (dry run: nothing is run, nothing is changed)\n' "$HOST"
  printf '[1/9] ssh -o BatchMode=yes -o ConnectTimeout=10 -- %s true   (must work without a prompt)\n' "$HOST"
  printf '[2/9] gh api repos/%s --jq .permissions.admin   (must print true)\n' "$REPO_SLUG"
  printf '[3/9] gh api %s: pick actions-runner-osx-arm64-<ver>.tar.gz and its sha256 digest (fails if absent)\n' "$RUNNER_RELEASE_PATH"
  printf '[4/9] tar bin/ and templates/ over ssh into ~/slipfork-ci-runner/.stage/\n'
  printf "[5/9] ssh %s '\$HOME/slipfork-ci-runner/.stage/bin/setup-remote.sh check --rust-toolchain %s%s' (reads job_running, needs_change, needs_register, missing_tools)\n" "$HOST" "$TOOLCHAIN" "$SHARED_ARG"
  printf '[6/9] job running and a change needed: refuse, nothing changed. No change needed: print up to date and exit 0\n'
  printf '[7/9] only if needs_register=yes: gh api -X POST repos/%s/actions/runners/registration-token --jq .token\n' "$REPO_SLUG"
  printf "[8/9] ssh %s '\$HOME/slipfork-ci-runner/.stage/bin/setup-remote.sh apply --runner-url %s --runner-sha256 <pinned> --runner-version <ver> --rust-toolchain %s%s' with stdin line 1 = %s\n" \
    "$HOST" "<release url>" "$TOOLCHAIN" "$SHARED_ARG" "$REGISTRATION_PLACEHOLDER"
  printf '[9/9] gh api repos/%s/actions/runners: up to 90 s for slipfork-mac to be online\n' "$REPO_SLUG"
}

check_gh_admin() {
  step 2 "checking admin rights on $REPO_SLUG"
  if ! command -v gh >/dev/null 2>&1; then
    fail "gh (GitHub CLI) is not installed on this machine" "install gh, run gh auth login, then re-run"
  fi
  local admin
  admin="$(gh api "repos/$REPO_SLUG" --jq .permissions.admin)" ||
    fail "could not read $REPO_SLUG from GitHub" "run gh auth status, then re-run"
  if [ "$admin" != true ]; then
    fail "your GitHub account is not an admin of $REPO_SLUG" "ask a repo admin to run the installer"
  fi
  ok "admin rights confirmed"
}

resolve_runner_release() {
  step 3 "resolving the latest actions/runner macOS arm64 release"
  local assets count name url digest
  assets="$(gh api "$RUNNER_RELEASE_PATH" --jq '.assets[] | select(.name | test("^actions-runner-osx-arm64-[0-9]+\\.[0-9]+\\.[0-9]+\\.tar\\.gz$")) | [.name, .browser_download_url, (.digest // "")] | @tsv')" ||
    fail "could not read the actions/runner latest release" "run gh auth status and check the network, then re-run"
  count="$(printf '%s' "$assets" | awk 'END { print NR }')"
  if [ "$count" != 1 ]; then
    fail "expected one macOS arm64 runner asset, found $count" "check the actions/runner release page"
  fi
  IFS=$'\t' read -r name url digest <<<"$assets"
  RUNNER_VERSION="${name#actions-runner-osx-arm64-}"
  RUNNER_VERSION="${RUNNER_VERSION%.tar.gz}"
  case "$url" in
    https://github.com/actions/runner/releases/download/*) ;;
    *) fail "runner asset URL is not on the actions/runner release page" "check the actions/runner release, then re-run" ;;
  esac
  case "$digest" in
    sha256:*) RUNNER_SHA="${digest#sha256:}" ;;
    *) fail "runner asset has no sha256 digest; refusing an unverified install" "check the release page, then re-run later" ;;
  esac
  if ! printf '%s' "$RUNNER_SHA" | grep -Eq '^[0-9a-f]{64}$'; then
    fail "runner asset digest is malformed; refusing an unverified install" "check the release page, then re-run later"
  fi
  RUNNER_URL="$url"
  ok "runner $RUNNER_VERSION (sha256 from the release digest)"
}

upload_stage() {
  step 4 "uploading the installer to ~/slipfork-ci-runner/.stage"
  if ! tar -C "$HERE" -cf - bin templates |
    ssh -o BatchMode=yes -o ConnectTimeout=10 -- "$HOST" \
      'rm -rf -- "$HOME/slipfork-ci-runner/.stage" && mkdir -p -- "$HOME/slipfork-ci-runner/.stage" && tar -xf - -C "$HOME/slipfork-ci-runner/.stage"'; then
    fail "could not upload the installer to $HOST" "check the ssh connection and disk space on the Mac"
  fi
  ok "installer uploaded"
}

check_mac() {
  step 5 "checking the Mac"
  local out key value
  out="$(ssh_mac "\$HOME/slipfork-ci-runner/.stage/bin/setup-remote.sh check --rust-toolchain $(printf '%q' "$TOOLCHAIN")$SHARED_ARG")" ||
    fail "the Mac check failed (details above)" "fix the reported problem on the Mac, then re-run"
  while IFS='=' read -r key value; do
    case "$key" in
      job_running) JOB_RUNNING="$value" ;;
      needs_change) NEEDS_CHANGE="$value" ;;
      needs_register) NEEDS_REGISTER="$value" ;;
      missing_tools) MISSING_TOOLS="$value" ;;
    esac
  done <<<"$out"
  case "$JOB_RUNNING" in
    yes | no) ;;
    *) fail "the Mac returned an unexpected check result" "run ~/slipfork-ci-runner/bin/ctl.sh status on the Mac" ;;
  esac
  case "$NEEDS_CHANGE" in
    yes | no) ;;
    *) fail "the Mac returned an unexpected check result" "run ~/slipfork-ci-runner/bin/ctl.sh status on the Mac" ;;
  esac
  case "$NEEDS_REGISTER" in
    yes | no) ;;
    *) fail "the Mac returned an unexpected check result" "run ~/slipfork-ci-runner/bin/ctl.sh status on the Mac" ;;
  esac
  if [ -n "$MISSING_TOOLS" ]; then
    fail "missing tools on the Mac: $MISSING_TOOLS" "install them on the Mac (git comes with: xcode-select --install), then re-run"
  fi
  ok "Mac reachable; job running: $JOB_RUNNING; change needed: $NEEDS_CHANGE; registration needed: $NEEDS_REGISTER"
}

decide_change() {
  step 6 "deciding what to change"
  if [ "$JOB_RUNNING" = yes ] && { [ "$NEEDS_CHANGE" = yes ] || [ "$NEEDS_REGISTER" = yes ]; }; then
    fail "a job is running; nothing was changed" \
      "wait for the job to finish, or stop it with ~/slipfork-ci-runner/bin/ctl.sh stop --force" 3
  fi
  if [ "$NEEDS_CHANGE" = no ] && [ "$NEEDS_REGISTER" = no ]; then
    ssh_mac "\$HOME/slipfork-ci-runner/.stage/bin/setup-remote.sh unstage" ||
      fail "could not remove the upload folder on the Mac" "remove ~/slipfork-ci-runner/.stage by hand on the Mac"
    printf 'already installed and up to date: nothing to do\n'
    exit 0
  fi
  ok "changes needed; applying"
}

fetch_token() {
  step 7 "fetching a registration token"
  if [ "$NEEDS_REGISTER" != yes ]; then
    printf 'no registration needed: no token is fetched\n'
    return 0
  fi
  TOKEN="$(gh api -X POST "repos/$REPO_SLUG/actions/runners/registration-token" --jq .token)" ||
    fail "could not get a registration token from GitHub" "run gh auth status; you need admin rights on $REPO_SLUG"
  if [ -z "$TOKEN" ]; then
    fail "GitHub returned an empty registration token" "run gh auth status, then re-run"
  fi
  ok "registration token received (not printed)"
}

apply_on_mac() {
  step 8 "applying the runner setup on the Mac"
  local cmd
  cmd="\$HOME/slipfork-ci-runner/.stage/bin/setup-remote.sh apply --runner-url $(printf '%q' "$RUNNER_URL") --runner-sha256 $(printf '%q' "$RUNNER_SHA") --runner-version $(printf '%q' "$RUNNER_VERSION") --rust-toolchain $(printf '%q' "$TOOLCHAIN")$SHARED_ARG"
  if [ -n "$TOKEN" ]; then
    if ! printf '%s\n' "$TOKEN" | ssh_mac "$cmd"; then
      TOKEN=""
      fail "the Mac setup failed (details above)" "fix the reported problem, then re-run install.sh"
    fi
    TOKEN=""
  else
    if ! ssh_mac "$cmd" </dev/null; then
      fail "the Mac setup failed (details above)" "fix the reported problem, then re-run install.sh"
    fi
  fi
  ok "runner files applied on the Mac"
}

wait_online() {
  step 9 "waiting for the runner to come online (up to 90 s)"
  local online="" attempt=0
  while [ "$attempt" -lt 9 ]; do
    online="$(gh api "repos/$REPO_SLUG/actions/runners" \
      --jq '.runners[] | select(.status == "online" and any(.labels[]; .name == "slipfork-mac")) | .name' || true)"
    if [ -n "$online" ]; then
      break
    fi
    attempt=$((attempt + 1))
    printf '  waiting for the runner to appear online… %ss/90s\n' "$((attempt * 10))"
    if [ "$attempt" -lt 9 ]; then
      sleep 10
    fi
  done
  if [ -z "$online" ]; then
    fail "runner not online after 90 s" "run ~/slipfork-ci-runner/bin/ctl.sh logs on the Mac, then ctl.sh status"
  fi
  ok "runner online"
}

main() {
  local arg
  for arg in ${1+"$@"}; do
    case "$arg" in
      --dry-run) DRY_RUN=yes ;;
      --) ;;
      -h | --help)
        usage
        exit 0
        ;;
      -*) fail "unknown option: $arg" "usage: ci/mac-runner/install.sh <mac-host> [--dry-run]" 2 ;;
      *)
        if [ -n "$HOST" ]; then
          fail "more than one host given" "usage: ci/mac-runner/install.sh <mac-host> [--dry-run]" 2
        fi
        HOST="$arg"
        ;;
    esac
  done
  if [ -z "$HOST" ]; then
    fail "no Mac host given" "usage: ci/mac-runner/install.sh <mac-host> [--dry-run]" 2
  fi
  if ! valid_host "$HOST"; then
    fail "the Mac host name is not valid" "use a plain host name or user@host (letters, digits and . _ @ : -)" 2
  fi
  read_toolchain
  if [ -n "$SHARED_SLOT" ]; then
    if ! printf '%s' "$SHARED_SLOT" | grep -Eq '^/[A-Za-z0-9._/-]+$' || [ -z "${SHARED_SLOT##*..*}" ]; then
      fail "CI_RUNNER_SHARED_SLOT is not an absolute path of letters, digits, . _ - and /" "fix or unset CI_RUNNER_SHARED_SLOT, then re-run"
    fi
    SHARED_ARG=" --shared-slot $(printf '%q' "$SHARED_SLOT")"
  fi

  if [ "$DRY_RUN" = yes ]; then
    print_plan
    exit 0
  fi

  step 1 "checking non-interactive ssh to the Mac"
  if ! ssh -o BatchMode=yes -o ConnectTimeout=10 -- "$HOST" true; then
    fail "cannot ssh to $HOST without a password prompt" "load your key into ssh-agent and check: ssh -o BatchMode=yes -- $HOST true"
  fi
  ok "ssh works without a prompt"

  check_gh_admin
  resolve_runner_release
  upload_stage
  check_mac
  decide_change
  fetch_token
  apply_on_mac
  wait_online

  printf '\nNext: run the Mac smoke test:\n  gh workflow run mac-smoke.yml --repo %s\n' "$REPO_SLUG"
}

main ${1+"$@"}
