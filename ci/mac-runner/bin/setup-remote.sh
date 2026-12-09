#!/usr/bin/env bash
# Runs ON the Mac (install.sh uploads it to ~/slipfork-ci-runner/.stage/bin). Modes:
#   check    read-only. Prints key=value lines: job_running, needs_change, needs_register, missing_tools.
#   apply    installs or updates the runner tree. The registration token is read from stdin line 1.
#   unstage  removes ~/slipfork-ci-runner/.stage.
# Options (check and apply): --runner-url U --runner-sha256 H --runner-version V --rust-toolchain T
#   --shared-slot DIR     (also take this directory as a slot, see take_shared_slot in lib.sh)
#   --skip rust,launchd   (used by the local test and by partial installs: skipped steps are not touched)
# Never cancels a running job: when one runs and a change is needed, apply exits 3 before changing anything,
# and it re-checks before each step that mutates the Mac.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
SRC_BIN="$here"
SRC_TPL="$here/../templates"
# shellcheck source-path=SCRIPTDIR
# shellcheck source=lib.sh
. "$here/lib.sh"
validate_home

MARKER_TEXT="slipfork Mac runner: created by ci/mac-runner/install.sh"
MODE="${1:-}"
URL=""
SHA=""
VERSION=""
TOOLCHAIN=""
SHARED_SLOT=""
SKIP=""
TOKEN=""
JOB_RUNNING=no
NEEDS_CHANGE=no
NEEDS_REGISTER=no
MISSING=""
RESTART=no
WROTE=no

# valid <regex> <value>: the value must be one line matching the regex.
valid() {
  case "$2" in
    '' | *$'\n'*) return 1 ;;
  esac
  printf '%s' "$2" | grep -Eq -- "$1"
}

# skipped <step>: true when --skip names that step.
skipped() {
  case ",$SKIP," in
    *",$1,"*) return 0 ;;
  esac
  return 1
}

set_option() {
  case "$1" in
    --runner-url)
      valid '^(https|file)://[A-Za-z0-9._/:~%@+-]+$' "$2" || die "--runner-url is malformed" "pass the runner tarball URL from install.sh"
      URL="$2"
      ;;
    --runner-sha256)
      valid '^[0-9a-f]{64}$' "$2" || die "--runner-sha256 is malformed" "pass the 64 lowercase hex digits of the pinned digest"
      SHA="$2"
      ;;
    --runner-version)
      valid '^[0-9]+\.[0-9]+\.[0-9]+$' "$2" || die "--runner-version is malformed" "pass a version such as 2.330.0"
      VERSION="$2"
      ;;
    --rust-toolchain)
      valid '^[0-9]+\.[0-9]+(\.[0-9]+)?$' "$2" || die "--rust-toolchain is malformed" "pass the channel from rust-toolchain.toml, such as 1.100.0"
      TOOLCHAIN="$2"
      ;;
    --shared-slot)
      shared_slot_path_ok "$2" || die "--shared-slot is malformed" "pass an absolute path of letters, digits, . _ - and /"
      SHARED_SLOT="$2"
      ;;
    --skip)
      case "$2" in
        '' | rust | launchd | rust,launchd | launchd,rust) SKIP="$2" ;;
        *) die "--skip accepts rust and launchd only" "use --skip rust,launchd or leave it out" 2 ;;
      esac
      ;;
  esac
}

parse_options() {
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --runner-url | --runner-sha256 | --runner-version | --rust-toolchain | --shared-slot | --skip)
        if [ "$#" -lt 2 ]; then
          die "$1 needs a value" "see the usage in ci/mac-runner/install.sh" 2
        fi
        set_option "$1" "$2"
        shift 2
        ;;
      *) die "unknown option: $1" "see the usage in ci/mac-runner/install.sh" 2 ;;
    esac
  done
}

need_option() {
  if [ -z "$2" ]; then
    die "$1 is required for apply" "run this through ci/mac-runner/install.sh" 2
  fi
}

note_change() {
  NEEDS_CHANGE=yes
  printf '  change: %s\n' "$1" >&2
}

add_missing() {
  MISSING="${MISSING:+$MISSING,}$1"
}

find_missing() {
  MISSING=""
  local tool
  for tool in curl tar shasum; do
    command -v "$tool" >/dev/null 2>&1 || add_missing "$tool"
  done
  if [ "$(uname)" = Darwin ]; then
    # Apple's git shim pops an install dialog when the Command Line Tools are absent: ask xcode-select first.
    xcode-select -p >/dev/null 2>&1 || add_missing git
  else
    command -v git >/dev/null 2>&1 || add_missing git
  fi
  if ! skipped launchd; then
    command -v launchctl >/dev/null 2>&1 || add_missing launchctl
  fi
}

# render <template>: fills the @HOME@ placeholder with the validated home directory.
render() {
  sed -e "s|@HOME@|$HOME|g" "$1"
}

# render_env: the runner's .env: the template, plus the shared slot line when --shared-slot was given.
render_env() {
  render "$SRC_TPL/runner.env.template"
  if [ -n "$SHARED_SLOT" ]; then
    printf 'CI_RUNNER_SHARED_SLOT=%s\n' "$SHARED_SLOT"
  fi
}

rustup_run() {
  CARGO_HOME="$CI_RUNNER_HOME/cargo" RUSTUP_HOME="$CI_RUNNER_HOME/rustup" \
    "$CI_RUNNER_HOME/cargo/bin/rustup" "$@"
}

# toolchain_present <channel>: true when rustup already has that channel installed.
toolchain_present() {
  [ -x "$CI_RUNNER_HOME/cargo/bin/rustup" ] || return 1
  rustup_run toolchain list | awk -v t="$1" '$1 == t || index($1, t "-") == 1 { found = 1 } END { exit found ? 0 : 1 }'
}

# write_if_changed <new-file> <dest> <mode>: replaces <dest> only when its content differs.
write_if_changed() {
  if cmp -s "$1" "$2"; then
    rm -f "$1"
    WROTE=no
    return 0
  fi
  chmod "$3" "$1"
  mv -f "$1" "$2"
  WROTE=yes
}

# refuse_foreign_folder: never adopt a ~/slipfork-ci-runner this installer did not create, so --purge can
# never delete data that is not ours. Empty directories and our own upload folder are fine.
refuse_foreign_folder() {
  if [ -L "$CI_RUNNER_HOME" ]; then
    die "$CI_RUNNER_HOME is a symlink; refusing to use it" "move the symlink away, then re-run install.sh"
  fi
  if [ ! -d "$CI_RUNNER_HOME" ] || [ -f "$MARKER_FILE" ]; then
    return 0
  fi
  if [ -n "$(find "$CI_RUNNER_HOME" -mindepth 1 -not -path "$STAGE_DIR" -not -path "$STAGE_DIR/*" -not \( -type d -empty \) -print | head -n 1)" ]; then
    die "$CI_RUNNER_HOME exists and was not created by this installer" \
      "move it away or choose another folder, then re-run install.sh"
  fi
}

# compute_state: fills the globals; each reason is printed to stderr. Creates nothing.
compute_state() {
  NEEDS_CHANGE=no
  NEEDS_REGISTER=no
  JOB_RUNNING=no
  find_missing
  if job_running; then
    JOB_RUNNING=yes
  fi
  if [ ! -f "$RUNNER_DIR/config.sh" ]; then
    note_change "runner is not installed"
  fi
  if [ ! -f "$MARKER_FILE" ]; then
    note_change "marker file is missing"
  fi
  local src
  for src in "$SRC_BIN"/*.sh; do
    if ! cmp -s "$src" "$CI_RUNNER_HOME/bin/$(basename "$src")"; then
      note_change "bin/$(basename "$src") differs"
    fi
  done
  if ! render_env | cmp -s - "$RUNNER_DIR/.env"; then
    note_change ".env differs"
  fi
  if ! skipped launchd; then
    if ! render "$SRC_TPL/ci-runner.plist.template" | cmp -s - "$AGENT_PLIST"; then
      note_change "launch agent plist differs"
    fi
    if ! agent_loaded; then
      note_change "launch agent is not loaded"
    fi
  fi
  if ! skipped rust; then
    if ! toolchain_present "$TOOLCHAIN"; then
      note_change "Rust toolchain $TOOLCHAIN is not installed"
    fi
  fi
  if ! registered; then
    NEEDS_REGISTER=yes
  fi
}

cmd_check() {
  compute_state
  printf 'job_running=%s\n' "$JOB_RUNNING"
  printf 'needs_change=%s\n' "$NEEDS_CHANGE"
  printf 'needs_register=%s\n' "$NEEDS_REGISTER"
  printf 'missing_tools=%s\n' "$MISSING"
}

# fetch_runner: downloads the pinned runner tarball and verifies it before anything is installed.
fetch_runner() {
  if [ -f "$RUNNER_DIR/config.sh" ]; then
    return 0
  fi
  local dl="$CI_RUNNER_HOME/downloads/runner.tar.gz" got
  log "  → downloading actions/runner $VERSION (~150 MB)"
  if ! curl -fL --progress-bar -o "$dl.part" "$URL"; then
    rm -f "$dl.part"
    die "could not download the runner tarball" "check the network, then re-run install.sh"
  fi
  got="$(shasum -a 256 "$dl.part" | awk '{print $1}')"
  if [ "$got" != "$SHA" ]; then
    rm -f "$dl.part"
    die "runner tarball sha256 does not match the pinned digest; nothing was installed" \
      "re-run install.sh; if it persists the pinned release changed, update the pin"
  fi
  mv -f "$dl.part" "$dl"
}

make_tree() {
  mkdir -p "$CI_RUNNER_HOME/runner" "$RUNNER_DIR/_work" "$CI_RUNNER_HOME/logs" \
    "$CI_RUNNER_HOME/downloads" "$CI_RUNNER_HOME/bin" "$CI_RUNNER_HOME/locks" \
    "$CI_RUNNER_HOME/cargo" "$CI_RUNNER_HOME/rustup"
  chmod 700 "$CI_RUNNER_HOME"
}

extract_runner() {
  local dl="$CI_RUNNER_HOME/downloads/runner.tar.gz"
  if [ -f "$RUNNER_DIR/config.sh" ]; then
    return 0
  fi
  tar -xzf "$dl" -C "$RUNNER_DIR"
  rm -f "$dl"
  if [ ! -f "$RUNNER_DIR/config.sh" ]; then
    die "the runner tarball did not contain config.sh" "re-run install.sh"
  fi
}

write_marker() {
  printf '%s\n' "$MARKER_TEXT" >"$MARKER_FILE.new"
  write_if_changed "$MARKER_FILE.new" "$MARKER_FILE" 644
}

install_bin() {
  local src dst
  for src in "$SRC_BIN"/*.sh; do
    dst="$CI_RUNNER_HOME/bin/$(basename "$src")"
    if ! cmp -s "$src" "$dst"; then
      cp "$src" "$dst.new"
      chmod 755 "$dst.new"
      mv -f "$dst.new" "$dst"
    fi
  done
}

install_templates() {
  render_env >"$RUNNER_DIR/.env.new"
  write_if_changed "$RUNNER_DIR/.env.new" "$RUNNER_DIR/.env" 600
  if [ "$WROTE" = yes ]; then
    RESTART=yes
  fi
  if ! skipped launchd; then
    mkdir -p "$(dirname "$AGENT_PLIST")"
    render "$SRC_TPL/ci-runner.plist.template" >"$AGENT_PLIST.new"
    write_if_changed "$AGENT_PLIST.new" "$AGENT_PLIST" 644
    if [ "$WROTE" = yes ]; then
      RESTART=yes
    fi
  fi
}

install_rust() {
  if skipped rust; then
    return 0
  fi
  local init="$CI_RUNNER_HOME/downloads/rustup-init"
  local base="https://static.rust-lang.org/rustup/dist/aarch64-apple-darwin/rustup-init"
  local want got
  if [ ! -x "$CI_RUNNER_HOME/cargo/bin/rustup" ]; then
    log "  → downloading rustup-init"
    if ! curl -fL --progress-bar -o "$init.part" "$base"; then
      rm -f "$init.part"
      die "could not download rustup-init" "check the network, then re-run install.sh"
    fi
    if ! curl -fsSL -o "$init.sha256.part" "$base.sha256"; then
      rm -f "$init.part" "$init.sha256.part"
      die "could not download the rustup-init checksum" "check the network, then re-run install.sh"
    fi
    want="$(awk '{ print $1; exit }' "$init.sha256.part")"
    if ! valid '^[0-9a-f]{64}$' "$want"; then
      rm -f "$init.part" "$init.sha256.part"
      die "rustup checksum file is malformed; nothing more was installed" "re-run install.sh later"
    fi
    got="$(shasum -a 256 "$init.part" | awk '{print $1}')"
    if [ "$got" != "$want" ]; then
      rm -f "$init.part" "$init.sha256.part"
      die "rustup-init sha256 does not match its published digest" "re-run install.sh later"
    fi
    rm -f "$init.sha256.part"
    mv -f "$init.part" "$init"
    chmod 755 "$init"
    guard_no_job
    CARGO_HOME="$CI_RUNNER_HOME/cargo" RUSTUP_HOME="$CI_RUNNER_HOME/rustup" \
      "$init" --no-modify-path --default-toolchain none -y
    rm -f "$init"
  fi
  if ! toolchain_present "$TOOLCHAIN"; then
    guard_no_job
    log "  → installing Rust $TOOLCHAIN (minimal profile, rustfmt, clippy)"
    rustup_run toolchain install "$TOOLCHAIN" --profile minimal -c rustfmt -c clippy
    rustup_run default "$TOOLCHAIN"
  fi
}

# register_runner: the token travels only in the environment of config.sh, never in argv or a file.
register_runner() {
  if [ -z "$TOKEN" ]; then
    die "no registration token on stdin" "run install.sh from the controller; it pipes the token"
  fi
  log "  → registering the runner as $RUNNER_NAME"
  if ! (cd "$RUNNER_DIR" && ACTIONS_RUNNER_INPUT_TOKEN="$TOKEN" ./config.sh --unattended --replace \
    --url "$REPO_URL" --name "$RUNNER_NAME" --labels "$RUNNER_LABELS" --work _work); then
    TOKEN=""
    die "runner registration failed" "run ~/slipfork-ci-runner/bin/ctl.sh logs, fix the cause, then re-run install.sh"
  fi
  TOKEN=""
  # Our own record of what was registered: written only after config.sh succeeded.
  expected_registration >"$REGISTERED_FILE.new"
  write_if_changed "$REGISTERED_FILE.new" "$REGISTERED_FILE" 600
}

apply_launchd() {
  if skipped launchd; then
    return 0
  fi
  guard_no_job
  if [ "$RESTART" = yes ]; then
    bootout_agent
  fi
  bootstrap_agent
}

write_version() {
  printf '%s\n' "$VERSION" >"$CI_RUNNER_HOME/runner.version.new"
  write_if_changed "$CI_RUNNER_HOME/runner.version.new" "$CI_RUNNER_HOME/runner.version" 644
}

read_token() {
  TOKEN=""
  if [ "$NEEDS_REGISTER" = yes ]; then
    IFS= read -r TOKEN || true
    if [ -z "$TOKEN" ]; then
      die "no registration token on stdin" "run install.sh from the controller; it pipes the token"
    fi
  fi
}

cmd_apply() {
  need_option "--runner-url" "$URL"
  need_option "--runner-sha256" "$SHA"
  need_option "--runner-version" "$VERSION"
  if ! skipped rust; then
    need_option "--rust-toolchain" "$TOOLCHAIN"
  fi
  refuse_foreign_folder
  compute_state
  if [ -n "$MISSING" ]; then
    die "missing tools on the Mac: $MISSING" "install them on the Mac, then re-run install.sh"
  fi
  if [ "$JOB_RUNNING" = yes ] && { [ "$NEEDS_CHANGE" = yes ] || [ "$NEEDS_REGISTER" = yes ]; }; then
    die "a job is running; nothing was changed" \
      "wait for it to finish, or stop it with ~/slipfork-ci-runner/bin/ctl.sh stop --force" 3
  fi
  if [ "$NEEDS_CHANGE" = no ] && [ "$NEEDS_REGISTER" = no ]; then
    log "already installed and up to date: nothing to do"
    remove_stage
    return 0
  fi
  read_token
  mkdir -p "$CI_RUNNER_HOME/downloads"
  fetch_runner
  guard_no_job
  make_tree
  extract_runner
  install_rust
  guard_no_job
  write_marker
  install_bin
  install_templates
  if [ "$NEEDS_REGISTER" = yes ]; then
    guard_no_job
    register_runner
  fi
  apply_launchd
  write_version
  remove_stage
  log "runner files are in place under ~/slipfork-ci-runner"
}

main() {
  case "$MODE" in
    check | apply | unstage) ;;
    *) die "usage: setup-remote.sh check|apply|unstage [options]" "run it through ci/mac-runner/install.sh" 2 ;;
  esac
  shift
  parse_options ${1+"$@"}
  if [ "$MODE" = check ] || [ "$MODE" = apply ]; then
    if ! skipped rust && [ -z "$TOOLCHAIN" ]; then
      die "--rust-toolchain is required unless rust is skipped" "pass the channel from rust-toolchain.toml" 2
    fi
  fi
  case "$MODE" in
    check) cmd_check ;;
    apply) cmd_apply ;;
    unstage) remove_stage ;;
  esac
}

main ${1+"$@"}
