#!/usr/bin/env bash
# Local test of the Mac runner scripts. Real files, real processes, real hooks; ssh and gh are never
# mocked: the on-Mac scripts run directly with HOME pointed at a scratch folder, and only the
# install.sh dry run is checked with sentinel ssh/gh binaries that must never be invoked.
#
# FIXTURE NOTE: the runner tarball built here is a fixture. The real config.sh would register the runner
# with GitHub, which a local test must not do, so the fixture config.sh only records how it was called
# (argv, and a sha256 of the token it got in its environment), writes a .runner file without labels
# like the real one, and deletes .runner on `remove`. Everything else under test is the real code path.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="$ROOT/bin"
INSTALL="$ROOT/install.sh"
UNINSTALL="$ROOT/uninstall.sh"
SCRATCH="$(mktemp -d /var/tmp/183-mac-runner-test.XXXXXX)"
PIDS=""
TOKEN="tok-test-$$-$(date +%s)-registration"
REMOVE_TOKEN="tok-remove-$$-$(date +%s)-removal"
ESC="$(printf '\033')"
URL=""
SHA=""
export CI_RUNNER_MIN_FREE_GB=1

cleanup() {
  local p
  for p in $PIDS; do
    kill "$p" 2>/dev/null || true
  done
  rm -rf -- "$SCRATCH"
}
trap cleanup EXIT

must() {
  local msg="$1"
  shift
  if ! "$@"; then
    printf 'FAIL: %s\n' "$msg" >&2
    exit 1
  fi
}

mustnot() {
  local msg="$1"
  shift
  if "$@"; then
    printf 'FAIL: %s\n' "$msg" >&2
    exit 1
  fi
}

pass() {
  printf 'ok %s: %s\n' "$1" "$2"
}

# new_home <case>: a fresh HOME for one case, under the scratch folder.
new_home() {
  mkdir -p "$SCRATCH/$1/home"
  HOME="$SCRATCH/$1/home"
  export HOME
}

mtime() {
  if stat -c %Y "$1" >/dev/null 2>&1; then
    stat -c %Y "$1"
  else
    stat -f %m "$1"
  fi
}

# fileid <path>: inode and mtime, on GNU and BSD stat alike.
fileid() {
  if stat -c '%i %.9Y' "$1" >/dev/null 2>&1; then
    stat -c '%i %.9Y' "$1"
  else
    stat -f '%i %Fm' "$1"
  fi
}

# snapshot: one line per path under HOME: relative path, sha256 (or dir/link), mtime.
snapshot() {
  local rel full sum
  (cd "$HOME" && find . | LC_ALL=C sort) | while IFS= read -r rel; do
    full="$HOME/$rel"
    if [ -L "$full" ]; then
      sum="link"
    elif [ -f "$full" ]; then
      sum="$(shasum -a 256 "$full" | awk '{print $1}')"
    else
      sum="dir"
    fi
    printf '%s %s %s\n' "$rel" "$sum" "$(mtime "$full")"
  done
}

# sha_of <string>: sha256 of a string, to compare secrets without writing them anywhere.
sha_of() {
  printf '%s' "$1" | shasum -a 256 | awk '{print $1}'
}

# child_gone <pid>: true when the process no longer exists or is a zombie.
child_gone() {
  local state
  state="$(ps -o stat= -p "$1" 2>/dev/null | tr -d ' ' || true)"
  case "$state" in
    '' | Z*) return 0 ;;
  esac
  return 1
}

# apply_with <sha>: the fixture install; the token travels on stdin line 1.
apply_with() {
  printf '%s\n' "$TOKEN" | "$BIN/setup-remote.sh" apply --runner-url "$URL" --runner-sha256 "$1" \
    --runner-version 2.330.0 --rust-toolchain 1.100.0 --skip rust,launchd
}

apply_fixture() {
  apply_with "$SHA"
}

remote_check() {
  "$BIN/setup-remote.sh" check --rust-toolchain 1.100.0 --skip rust,launchd
}

no_escape() {
  case "$1" in
    *"$ESC"*) return 1 ;;
  esac
  return 0
}

# ---- fixture runner tarball (real tar.gz with a real sha256) -------------------------------------
FIX_SRC="$SCRATCH/fixture/src"
mkdir -p "$FIX_SRC/bin"
cat >"$FIX_SRC/config.sh" <<'FIXTURE'
#!/usr/bin/env bash
# FIXTURE, not the GitHub runner: never contacts GitHub. Records argv and a sha256 of the token it got.
set -eu
printf '%s\n' "$@" >"$PWD/fixture-argv.txt"
printf 'token_env_sha256=%s\n' "$(printf '%s' "${ACTIONS_RUNNER_INPUT_TOKEN:-}" | shasum -a 256 | awk '{print $1}')" >"$PWD/fixture-env.txt"
case "$*" in
  *remove*)
    rm -f "$PWD/.runner"
    exit 0
    ;;
esac
# Like the real config.sh, .runner records the agent and the server, never the labels.
printf '%s\n' '{"agentName":"slipfork-mac","gitHubUrl":"https://github.com/OffworldNexus/slipfork","workFolder":"_work"}' >"$PWD/.runner"
FIXTURE
cat >"$FIX_SRC/run.sh" <<'FIXTURE'
#!/usr/bin/env bash
exit 0
FIXTURE
printf '#!/usr/bin/env bash\nexit 0\n' >"$FIX_SRC/bin/Runner.Listener"
chmod 755 "$FIX_SRC/config.sh" "$FIX_SRC/run.sh" "$FIX_SRC/bin/Runner.Listener"
tar -C "$FIX_SRC" -czf "$SCRATCH/fixture/runner.tar.gz" .
URL="file://$SCRATCH/fixture/runner.tar.gz"
SHA="$(shasum -a 256 "$SCRATCH/fixture/runner.tar.gz" | awk '{print $1}')"
WRONG_SHA="$(printf '%064d' 0)"

# ---- case 1: check on an empty HOME reports work and creates nothing ----------------------------
new_home c1
out="$(remote_check 2>/dev/null)"
must "check did not report needs_change=yes" grep -q '^needs_change=yes$' <<<"$out"
must "check did not report needs_register=yes" grep -q '^needs_register=yes$' <<<"$out"
must "check reported missing tools" grep -q '^missing_tools=$' <<<"$out"
must "check created files under HOME" test -z "$(ls -A "$HOME")"
pass 1 "check on an empty HOME: needs_change=yes, needs_register=yes, nothing created"

# ---- case 2: apply installs the tree; the token reaches config.sh only through its environment ---
new_home c2
RUNNER_DIR="$HOME/slipfork-ci-runner/runner"
apply_fixture >/dev/null 2>"$SCRATCH/c2.err"
must "runner config.sh was not installed" test -x "$RUNNER_DIR/config.sh"
must "config.sh did not write .runner" test -f "$RUNNER_DIR/.runner"
must "registration record lacks the runner name or labels" grep -qx 'labels=self-hosted,macOS,ARM64,slipfork-mac' "$HOME/slipfork-ci-runner/.registered"
must "bin/setup-remote.sh was not installed" test -x "$HOME/slipfork-ci-runner/bin/setup-remote.sh"
must "bin/lib.sh was not installed" test -f "$HOME/slipfork-ci-runner/bin/lib.sh"
must "bin/hook-job-started.sh was not installed" test -x "$HOME/slipfork-ci-runner/bin/hook-job-started.sh"
must "runner .env was not rendered" grep -q "^CARGO_HOME=$HOME/slipfork-ci-runner/cargo\$" "$RUNNER_DIR/.env"
must "marker file was not written" test -f "$HOME/slipfork-ci-runner/.ci-runner-marker"
must "config.sh did not get the token's sha256 in its environment" \
  grep -qx "token_env_sha256=$(sha_of "$TOKEN")" "$RUNNER_DIR/fixture-env.txt"
mustnot "the token appeared in config.sh argv" grep -qF -- "$TOKEN" "$RUNNER_DIR/fixture-argv.txt"
mustnot "the token string appears in a file under HOME" grep -rqF -- "$TOKEN" "$HOME"
mustnot "the download was not removed" test -e "$HOME/slipfork-ci-runner/downloads/runner.tar.gz"
pass 2 "apply installs the tree; config.sh env carries the token's sha256; never in argv or any file under HOME"

# ---- case 3: a wrong sha256 aborts, deletes the download and installs nothing; a bad URL leaves no .part
new_home c3
rc=0
apply_with "$WRONG_SHA" >/dev/null 2>"$SCRATCH/c3.err" || rc=$?
must "apply with a wrong sha256 exited 0" test "$rc" -ne 0
must "apply did not report the sha256 mismatch" grep -q 'does not match the pinned digest' "$SCRATCH/c3.err"
mustnot "a download was left behind" test -e "$HOME/slipfork-ci-runner/downloads/runner.tar.gz"
mustnot "a partial download was left behind" test -e "$HOME/slipfork-ci-runner/downloads/runner.tar.gz.part"
mustnot "runner config.sh was installed despite the mismatch" test -e "$HOME/slipfork-ci-runner/runner/config.sh"
mustnot "bin scripts were installed despite the mismatch" test -e "$HOME/slipfork-ci-runner/bin/setup-remote.sh"
mustnot "the env file was rendered despite the mismatch" test -e "$HOME/slipfork-ci-runner/runner/.env"
new_home c3b
rc=0
printf '%s\n' "$TOKEN" | "$BIN/setup-remote.sh" apply --runner-url "file://$SCRATCH/does-not-exist.tar.gz" \
  --runner-sha256 "$SHA" --runner-version 2.330.0 --rust-toolchain 1.100.0 --skip rust,launchd \
  >/dev/null 2>"$SCRATCH/c3b.err" || rc=$?
must "a failed download did not fail the apply" test "$rc" -ne 0
must "a failed download did not say so" grep -q 'could not download the runner tarball' "$SCRATCH/c3b.err"
mustnot "a failed download left a .part file" test -e "$HOME/slipfork-ci-runner/downloads/runner.tar.gz.part"
pass 3 "wrong sha256 aborts (exit $rc), deletes the download, installs nothing; a failed download leaves no .part"

# ---- case 4: a second apply and check change nothing; deleting only .env touches nothing else ----
new_home c4
apply_fixture >/dev/null 2>&1
snapshot >"$SCRATCH/c4.before"
out="$(remote_check 2>/dev/null)"
must "check after install did not report needs_change=no" grep -q '^needs_change=no$' <<<"$out"
must "check after install did not report needs_register=no" grep -q '^needs_register=no$' <<<"$out"
msg="$("$BIN/setup-remote.sh" apply --runner-url "$URL" --runner-sha256 "$SHA" \
  --runner-version 2.330.0 --rust-toolchain 1.100.0 --skip rust,launchd </dev/null 2>&1)"
must "second apply did not report up to date" grep -q 'already installed and up to date: nothing to do' <<<"$msg"
snapshot >"$SCRATCH/c4.after"
must "a second apply changed files under HOME (listing, sha256 or mtime differs)" cmp -s "$SCRATCH/c4.before" "$SCRATCH/c4.after"
ids() {
  local f
  for f in "$HOME/slipfork-ci-runner/bin/"*.sh "$HOME/slipfork-ci-runner/.ci-runner-marker"; do
    printf '%s %s\n' "$f" "$(fileid "$f")"
  done
}
ids >"$SCRATCH/c4.ids.before"
rm -f "$HOME/slipfork-ci-runner/runner/.env"
apply_fixture >/dev/null 2>&1
must ".env was not re-rendered after it was deleted" test -f "$HOME/slipfork-ci-runner/runner/.env"
ids >"$SCRATCH/c4.ids.after"
must "deleting only .env replaced bin scripts or the marker (inode or mtime changed)" cmp -s "$SCRATCH/c4.ids.before" "$SCRATCH/c4.ids.after"
pass 4 "second apply and check change nothing; deleting only .env leaves bin/ and the marker untouched (inode and mtime)"

# ---- case 5: a running job blocks every change; stop and restart refuse; teardown refuses --------
new_home c5
apply_fixture >/dev/null 2>&1
RUNNER_DIR="$HOME/slipfork-ci-runner/runner"
cp "$(command -v sleep)" "$RUNNER_DIR/bin/Runner.Worker"
"$RUNNER_DIR/bin/Runner.Worker" 300 &
WORKER_PID=$!
PIDS="$PIDS $WORKER_PID"
sleep 1
out="$(remote_check 2>/dev/null)"
must "check did not report job_running=yes while Runner.Worker runs" grep -q '^job_running=yes$' <<<"$out"
mkdir -p "$HOME/Library/LaunchAgents"
printf 'plist kept by the refusal test\n' >"$HOME/Library/LaunchAgents/app.offworld-nexus.slipfork.ci-runner.plist"
rm -f "$RUNNER_DIR/.env"
snapshot >"$SCRATCH/c5.before"
rc=0
apply_with "$SHA" >/dev/null 2>"$SCRATCH/c5.err" || rc=$?
must "apply during a job exited $rc, expected 3" test "$rc" -eq 3
must "apply during a job did not say a job is running" grep -q 'a job is running' "$SCRATCH/c5.err"
snapshot >"$SCRATCH/c5.after"
must "a refused apply changed something under HOME" cmp -s "$SCRATCH/c5.before" "$SCRATCH/c5.after"
mustnot ".env was rewritten while a job ran" test -e "$RUNNER_DIR/.env"
rc=0
"$BIN/ctl.sh" stop >/dev/null 2>"$SCRATCH/c5.stop" || rc=$?
must "ctl.sh stop did not refuse (rc=$rc)" test "$rc" -ne 0
must "ctl.sh stop did not say a job is running" grep -q 'a job is running' "$SCRATCH/c5.stop"
rc=0
"$BIN/ctl.sh" restart >/dev/null 2>"$SCRATCH/c5.restart" || rc=$?
must "ctl.sh restart did not refuse (rc=$rc)" test "$rc" -ne 0
must "ctl.sh restart did not say a job is running" grep -q 'a job is running' "$SCRATCH/c5.restart"
rc=0
printf '%s\n' "$REMOVE_TOKEN" | "$BIN/teardown-remote.sh" --purge >/dev/null 2>"$SCRATCH/c5.td" || rc=$?
must "teardown --purge during a job exited $rc, expected 3" test "$rc" -eq 3
must "teardown --purge during a job did not say a job is running" grep -q 'a job is running' "$SCRATCH/c5.td"
must "teardown --purge during a job removed .registered" test -f "$HOME/slipfork-ci-runner/.registered"
must "teardown --purge during a job removed the launch agent plist" test -f "$HOME/Library/LaunchAgents/app.offworld-nexus.slipfork.ci-runner.plist"
kill "$WORKER_PID" 2>/dev/null || true
wait "$WORKER_PID" 2>/dev/null || true
pass 5 "running Runner.Worker: apply exits 3 changing nothing (HOME listing identical); ctl stop/restart and teardown --purge refuse"

# ---- case 6: hooks: free-space gate, heavy-build slot, live and stale holders, release rules -----
new_home c6
LOCK="$HOME/slipfork-ci-runner/locks/heavy"
GITHUB_REPOSITORY="owner/repo" GITHUB_RUN_ID="42" "$BIN/hook-job-started.sh" >"$SCRATCH/c6.start" 2>&1
must "started hook did not take the heavy-build slot" test -d "$LOCK"
must "slot pid is not this test's pid" test "$(cat "$LOCK/pid")" = "$$"
must "slot does not record the repo" grep -q 'owner/repo' "$LOCK/repo"
must "slot does not record the run id" grep -qx '42' "$LOCK/run_id"
rc=0
CI_RUNNER_LOCK_WAIT_SECS=2 "$BIN/hook-job-started.sh" >"$SCRATCH/c6.wait" 2>&1 || rc=$?
must "a second started hook with a live holder did not fail" test "$rc" -ne 0
must "a second started hook did not say the slot is still held" grep -q 'still held' "$SCRATCH/c6.wait"
must "a live holder's slot was overwritten" test "$(cat "$LOCK/pid")" = "$$"
# A lock with no pid yet is being taken: a fresh one is waited for, never reclaimed.
rm -rf -- "$LOCK"
mkdir "$LOCK"
rc=0
CI_RUNNER_LOCK_WAIT_SECS=2 "$BIN/hook-job-started.sh" >"$SCRATCH/c6.young" 2>&1 || rc=$?
must "a fresh lock with no pid did not make the hook fail (rc=$rc)" test "$rc" -ne 0
must "a fresh lock with no pid was not reported as still held" grep -q 'still held' "$SCRATCH/c6.young"
must "a fresh lock with no pid was removed" test -d "$LOCK"
# The same lock, older than 15 s, is stale: reclaimed at once.
touch -t 200001010000 "$LOCK"
"$BIN/hook-job-started.sh" >"$SCRATCH/c6.old" 2>&1
must "an old lock with no pid was not reclaimed" test "$(cat "$LOCK/pid")" = "$$"
must "an old lock with no pid was not logged as reclaimed" grep -q 'reclaiming stale' "$SCRATCH/c6.old"
# A lock whose holder is dead is stale.
(exit 0) &
DEAD_PID=$!
wait "$DEAD_PID" 2>/dev/null || true
printf '%s\n' "$DEAD_PID" >"$LOCK/pid"
"$BIN/hook-job-started.sh" >"$SCRATCH/c6.stale" 2>&1
must "a stale slot was not reclaimed" test "$(cat "$LOCK/pid")" = "$$"
must "a stale slot reclaim was not logged" grep -q 'reclaiming stale' "$SCRATCH/c6.stale"
"$BIN/hook-job-completed.sh" >"$SCRATCH/c6.done" 2>&1
mustnot "completed did not release our own slot" test -e "$LOCK"
rc=0
"$BIN/hook-job-completed.sh" >/dev/null 2>&1 || rc=$?
must "completed with no slot did not exit 0 (rc=$rc)" test "$rc" -eq 0
sleep 300 &
OTHER_PID=$!
PIDS="$PIDS $OTHER_PID"
mkdir -p "$LOCK"
printf '%s\n' "$OTHER_PID" >"$LOCK/pid"
rc=0
"$BIN/hook-job-completed.sh" >/dev/null 2>&1 || rc=$?
must "completed exited $rc for a slot it does not hold" test "$rc" -eq 0
must "completed released a slot held by another live pid" test -d "$LOCK"
rm -rf -- "$LOCK"
rc=0
CI_RUNNER_MIN_FREE_GB=99999999 "$BIN/hook-job-started.sh" >"$SCRATCH/c6.space" 2>&1 || rc=$?
must "started hook passed the free-space gate with 99999999 GB required" test "$rc" -ne 0
must "free-space failure did not name the free GB" grep -q 'GB free' "$SCRATCH/c6.space"
mustnot "free-space failure still took the slot" test -e "$LOCK"
kill "$OTHER_PID" 2>/dev/null || true
pass 6 "hooks: slot taken, live holder times out, fresh no-pid lock waited for, old and dead-holder locks reclaimed, completed releases only its own slot, free-space gate"

# ---- case 7: teardown --purge refuses a symlink, a folder without the marker, or a symlinked marker --
new_home c7a
mkdir -p "$SCRATCH/c7a/elsewhere"
ln -s "$SCRATCH/c7a/elsewhere" "$HOME/slipfork-ci-runner"
rc=0
printf '%s\n' "$REMOVE_TOKEN" | "$BIN/teardown-remote.sh" --purge >/dev/null 2>"$SCRATCH/c7a.err" || rc=$?
must "purge followed a symlinked ci-runner (rc=$rc)" test "$rc" -ne 0
must "purge did not report the symlink" grep -q 'symlink' "$SCRATCH/c7a.err"
must "purge touched the symlink target" test -d "$SCRATCH/c7a/elsewhere"

new_home c7b
mkdir -p "$HOME/slipfork-ci-runner/runner"
rc=0
printf '%s\n' "$REMOVE_TOKEN" | "$BIN/teardown-remote.sh" --purge >/dev/null 2>"$SCRATCH/c7b.err" || rc=$?
must "purge deleted a folder with no marker (rc=$rc)" test "$rc" -ne 0
must "purge did not report the missing marker" grep -q 'marker' "$SCRATCH/c7b.err"
must "folder without a marker was deleted" test -d "$HOME/slipfork-ci-runner/runner"

new_home c7c
mkdir -p "$HOME/slipfork-ci-runner/runner" "$SCRATCH/c7c"
printf 'real marker elsewhere\n' >"$SCRATCH/c7c/marker-real"
ln -s "$SCRATCH/c7c/marker-real" "$HOME/slipfork-ci-runner/.ci-runner-marker"
rc=0
printf '%s\n' "$REMOVE_TOKEN" | "$BIN/teardown-remote.sh" --purge >/dev/null 2>"$SCRATCH/c7c.err" || rc=$?
must "purge accepted a symlinked marker (rc=$rc)" test "$rc" -ne 0
must "purge with a symlinked marker deleted the folder" test -d "$HOME/slipfork-ci-runner/runner"

new_home c7d
apply_fixture >/dev/null 2>&1
printf '%s\n' "$REMOVE_TOKEN" | "$BIN/teardown-remote.sh" --purge >"$SCRATCH/c7d.out" 2>&1
mustnot "purge left ~/slipfork-ci-runner behind" test -e "$HOME/slipfork-ci-runner"
pass 7 "teardown --purge refuses a symlinked folder, a folder without the marker and a symlinked marker; deletes a good install"

# ---- case 8: install.sh dry run runs nothing; hostile hosts are rejected; no colour codes off a TTY -
new_home c8
SENT="$SCRATCH/sentinel"
mkdir -p "$SENT/bin"
for tool in ssh gh; do
  printf '#!/bin/sh\necho invoked >>"%s/%s.called"\nexit 1\n' "$SENT" "$tool" >"$SENT/bin/$tool"
  chmod 755 "$SENT/bin/$tool"
done
PATH_SENTINEL="$SENT/bin:/usr/bin:/bin"
out="$(PATH="$PATH_SENTINEL" "$INSTALL" --dry-run somehost 2>&1)"
for n in 1 2 3 4 5 6 7 8 9; do
  must "dry run does not print step $n of 9" grep -q "\[$n/9\]" <<<"$out"
done
must "dry run output contains terminal colour codes" no_escape "$out"
mustnot "dry run invoked ssh or gh" test -e "$SENT/ssh.called" -o -e "$SENT/gh.called"
rc=0
err="$(PATH="$PATH_SENTINEL" "$INSTALL" --dry-run somehost 2>&1 >/dev/null)" || rc=$?
must "dry run exited non-zero on stderr capture (rc=$rc)" test "$rc" -eq 0
must "dry run stderr contains terminal colour codes" no_escape "$err"
rc=0
err="$(PATH="$PATH_SENTINEL" "$INSTALL" -oProxyCommand=x 2>&1 >/dev/null)" || rc=$?
must "install.sh accepted an option-looking argument (rc=$rc, expected 2)" test "$rc" -eq 2
must "install.sh did not reject an option-looking argument as an unknown option" grep -q 'unknown option' <<<"$err"
must "a rejected argument printed terminal colour codes" no_escape "$err"
rc=0
err="$(PATH="$PATH_SENTINEL" "$INSTALL" -- -oProxyCommand=x 2>&1 >/dev/null)" || rc=$?
must "install.sh accepted a host after -- that starts with a dash (rc=$rc, expected 2)" test "$rc" -eq 2
rc=0
err="$(PATH="$PATH_SENTINEL" "$INSTALL" 'bad;host' 2>&1 >/dev/null)" || rc=$?
must "install.sh accepted a host with shell metacharacters (rc=$rc, expected 2)" test "$rc" -eq 2
must "install.sh did not say the host name is not valid" grep -q 'not valid' <<<"$err"
rc=0
err="$(PATH="$PATH_SENTINEL" "$UNINSTALL" -- -oProxyCommand=x 2>&1 >/dev/null)" || rc=$?
must "uninstall.sh accepted a host after -- that starts with a dash (rc=$rc, expected 2)" test "$rc" -eq 2
mustnot "a rejected host still invoked ssh or gh" test -e "$SENT/ssh.called" -o -e "$SENT/gh.called"
pass 8 "install.sh --dry-run prints steps 1..9, runs no ssh or gh, and prints no colour codes off a TTY; dash-leading and malformed hosts are rejected with exit 2"

# ---- case 9: our registration record decides needs_register; teardown forgets it and the token stays out -
new_home c9
apply_fixture >/dev/null 2>&1
RUNNER_DIR="$HOME/slipfork-ci-runner/runner"
out="$(remote_check 2>/dev/null)"
must "fresh install: check did not report needs_register=no" grep -q '^needs_register=no$' <<<"$out"
rm -f "$HOME/slipfork-ci-runner/.registered"
out="$(remote_check 2>/dev/null)"
must "deleting .registered did not make needs_register=yes" grep -q '^needs_register=yes$' <<<"$out"
printf 'url=https://example.invalid/other\nname=slipfork-mac\nlabels=self-hosted,macOS,ARM64,slipfork-mac\n' >"$HOME/slipfork-ci-runner/.registered"
out="$(remote_check 2>/dev/null)"
must "a record for another repo url did not make needs_register=yes" grep -q '^needs_register=yes$' <<<"$out"
apply_fixture >/dev/null 2>&1
out="$(remote_check 2>/dev/null)"
must "re-registering did not restore needs_register=no" grep -q '^needs_register=no$' <<<"$out"
printf '%s\n' "$REMOVE_TOKEN" | "$BIN/teardown-remote.sh" >/dev/null 2>&1
mustnot "teardown left runner/.runner behind" test -e "$RUNNER_DIR/.runner"
mustnot "the removal token appeared in config.sh argv" grep -qF -- "$REMOVE_TOKEN" "$RUNNER_DIR/fixture-argv.txt"
must "config.sh remove did not get the removal token's sha256 in its environment" \
  grep -qx "token_env_sha256=$(sha_of "$REMOVE_TOKEN")" "$RUNNER_DIR/fixture-env.txt"
mustnot "teardown left the registration record behind" test -e "$HOME/slipfork-ci-runner/.registered"
must "teardown without --purge removed the runner folder" test -d "$RUNNER_DIR"
out="$(remote_check 2>/dev/null)"
must "after teardown check did not report needs_register=yes" grep -q '^needs_register=yes$' <<<"$out"
pass 9 "registration record: deleting or changing it re-registers; teardown removes .runner and the record; the removal token stays out of argv"

# ---- case 10: stop --force kills the job tree (worker and its child), then frees the slot -------
new_home c10
apply_fixture >/dev/null 2>&1
RUNNER_DIR="$HOME/slipfork-ci-runner/runner"
LOCK="$HOME/slipfork-ci-runner/locks/heavy"
cat >"$RUNNER_DIR/bin/Runner.Worker" <<'WORKER'
#!/bin/sh
# FIXTURE job: a worker with one real child process, to prove the kill reaches descendants.
sleep 300 &
wait
WORKER
chmod 755 "$RUNNER_DIR/bin/Runner.Worker"
"$RUNNER_DIR/bin/Runner.Worker" &
WORKER_PID=$!
PIDS="$PIDS $WORKER_PID"
sleep 1
CHILD="$(pgrep -P "$WORKER_PID" | head -n 1 || true)"
must "the fixture worker has no child process" test -n "$CHILD"
mkdir -p "$LOCK"
printf '%s\n' "$WORKER_PID" >"$LOCK/pid"
rc=0
"$BIN/ctl.sh" stop --force >/dev/null 2>"$SCRATCH/c10.err" || rc=$?
must "ctl stop --force did not reach the launchd step (rc=$rc)" grep -q 'launchd is only available on macOS' "$SCRATCH/c10.err"
wait "$WORKER_PID" 2>/dev/null || true
must "the worker survived stop --force" child_gone "$WORKER_PID"
must "the worker's child process survived stop --force" child_gone "$CHILD"
mustnot "the heavy-build slot survived stop --force" test -e "$LOCK"
pass 10 "ctl stop --force: the worker and its child are gone and the heavy-build slot is released"

# ---- case 11: a ~/slipfork-ci-runner this installer did not create is never adopted -----------------------
new_home c11
mkdir -p "$HOME/slipfork-ci-runner"
printf 'someone else data\n' >"$HOME/slipfork-ci-runner/notes.txt"
rc=0
apply_fixture >/dev/null 2>"$SCRATCH/c11.err" || rc=$?
must "apply adopted a foreign ci-runner folder (rc=$rc)" test "$rc" -ne 0
must "apply did not say the folder was not created by this installer" grep -q 'was not created by this installer' "$SCRATCH/c11.err"
must "the foreign file was changed" grep -qx 'someone else data' "$HOME/slipfork-ci-runner/notes.txt"
mustnot "apply created a runner inside a foreign folder" test -e "$HOME/slipfork-ci-runner/runner"
mustnot "apply wrote a marker into a foreign folder" test -e "$HOME/slipfork-ci-runner/.ci-runner-marker"
pass 11 "a ~/slipfork-ci-runner without the marker and with foreign data is refused and left untouched"

# ---- case 12: a shared slot (a directory another tool on the Mac also uses) is taken and released ----
new_home c12
SHARED="$SCRATCH/c12/heavy.lock.3"
LOCK="$HOME/slipfork-ci-runner/locks/heavy"
MARK="$HOME/slipfork-ci-runner/locks/shared-held"
apply_fixture >/dev/null 2>&1
rc=0
"$BIN/setup-remote.sh" apply --runner-url "$URL" --runner-sha256 "$SHA" --runner-version 2.330.0 --rust-toolchain 1.100.0 \
  --skip rust,launchd --shared-slot relative/path </dev/null >/dev/null 2>"$SCRATCH/c12.bad" || rc=$?
must "a relative --shared-slot was accepted" test "$rc" -ne 0
out="$("$BIN/setup-remote.sh" check --rust-toolchain 1.100.0 --skip rust,launchd --shared-slot "$SHARED" 2>/dev/null)"
must "a new shared slot did not make check report needs_change=yes" grep -q '^needs_change=yes$' <<<"$out"
"$BIN/setup-remote.sh" apply --runner-url "$URL" --runner-sha256 "$SHA" --runner-version 2.330.0 --rust-toolchain 1.100.0 \
  --skip rust,launchd --shared-slot "$SHARED" </dev/null >/dev/null 2>&1
must "the runner .env does not name the shared slot" grep -qx "CI_RUNNER_SHARED_SLOT=$SHARED" "$HOME/slipfork-ci-runner/runner/.env"
out="$("$BIN/setup-remote.sh" check --rust-toolchain 1.100.0 --skip rust,launchd --shared-slot "$SHARED" 2>/dev/null)"
must "after apply with the shared slot, check still reports a change" grep -q '^needs_change=no$' <<<"$out"
# The started hook takes our slot and the shared one, and records itself the way the other tool does.
CI_RUNNER_SHARED_SLOT="$SHARED" GITHUB_REPOSITORY="owner/repo" GITHUB_RUN_ID="77" "$BIN/hook-job-started.sh" >"$SCRATCH/c12.start" 2>&1
must "started hook did not take our slot" test -d "$LOCK"
must "started hook did not take the shared slot" test -d "$SHARED"
must "the shared slot does not name the holder" grep -q '^holder=slipfork-mac run=77 repo=owner/repo$' "$SHARED/info"
must "the shared slot does not record our pid" grep -q "^pid=$$ host=" "$SHARED/info"
must "ctl status does not show the shared slot" grep -q '^shared slot: held' <("$BIN/ctl.sh" status 2>&1)
CI_RUNNER_SHARED_SLOT="$SHARED" "$BIN/hook-job-completed.sh" >"$SCRATCH/c12.done" 2>&1
mustnot "completed did not release the shared slot" test -e "$SHARED"
mustnot "completed did not remove the shared marker" test -e "$MARK"
mustnot "completed did not release our slot" test -e "$LOCK"
# A shared slot held by someone else: wait, time out, give our own slot back, never touch theirs.
mkdir "$SHARED"
printf 'holder=someone-else\npurpose=build\n' >"$SHARED/info"
rc=0
CI_RUNNER_SHARED_SLOT="$SHARED" CI_RUNNER_LOCK_WAIT_SECS=2 "$BIN/hook-job-started.sh" >"$SCRATCH/c12.wait" 2>&1 || rc=$?
must "the hook took a shared slot held by someone else (rc=$rc)" test "$rc" -ne 0
must "the hook did not say the shared slot is still held" grep -q 'shared heavy-build slot .* still held' "$SCRATCH/c12.wait"
must "the hook did not name the other holder while waiting" grep -q 'someone-else' "$SCRATCH/c12.wait"
mustnot "the hook kept our slot after the shared wait failed" test -e "$LOCK"
must "the other tool's slot was removed" test -d "$SHARED"
must "the other tool's info was changed" grep -qx 'holder=someone-else' "$SHARED/info"
"$BIN/hook-job-completed.sh" >/dev/null 2>&1
must "completed released a shared slot it never took" test -d "$SHARED"
# A marker left by a job that never finished is released when the next job starts.
rm -rf -- "$SHARED"
CI_RUNNER_SHARED_SLOT="$SHARED" "$BIN/hook-job-started.sh" >/dev/null 2>&1
rm -rf -- "$LOCK"
CI_RUNNER_SHARED_SLOT="$SHARED" "$BIN/hook-job-started.sh" >"$SCRATCH/c12.leftover" 2>&1
must "a leftover shared slot was not released and retaken" test -d "$SHARED"
must "a leftover shared slot release was not logged" grep -q 'shared heavy-build slot released' "$SCRATCH/c12.leftover"
CI_RUNNER_SHARED_SLOT="$SHARED" "$BIN/hook-job-completed.sh" >/dev/null 2>&1
mustnot "the shared slot survived the final completed hook" test -e "$SHARED"
pass 12 "shared slot: written to .env, taken after ours with the other tool's info fields, waited for and never taken from another holder, released only when ours"

printf 'all 12 cases passed\n'
