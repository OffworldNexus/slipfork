"""Bash renderers for the lab VM: store reset, reap, sync replace and demo seed."""

from __future__ import annotations

from do_vm.config import (
    REMOTE_USER,
    REMOTE_TREE,
    REMOTE_STAGING,
    SUITE_TEST_ROOT,
    SUITE_RUNTIME_DIR,
    LIVE_RUNTIME_DIR,
    ProvisionConfig,
    PROVISION,
)
from do_vm.shell import sh_quote
from do_vm.units import user_unit_steps


STORE_DIRNAME = ".slipfork-store"


def store_subvolume_scope_awk() -> str:
    """Return the awk program that keeps only the subvolumes strictly inside the store.

    Run as `awk -v rel=<store path relative to the Btrfs top level>`. Input is
    `btrfs subvolume list -o .` output (`ID n gen n top level n path <p>`). Only `<p>` values under
    `<rel>/` are printed; the store itself and any `..` component are rejected, so a delete target
    can never leave the store.
    """
    return r"""{ p = $0
  if (sub(/^ID [0-9]+ gen [0-9]+ top level [0-9]+ path /, "", p) == 0) next
  if (index(p, rel "/") == 1 && p !~ /(^|\/)\.\.(\/|$)/) print p
}"""


def render_daemon_reap(
    runtime: str = SUITE_RUNTIME_DIR,
    test_root: str = SUITE_TEST_ROOT,
    live_runtime: str = LIVE_RUNTIME_DIR,
    *,
    end_of_run: bool = False,
) -> str:
    """Stop the lab daemons under the suite runtime, the test root or the live runtime base.

    Scope: a process is a lab daemon only when its `XDG_RUNTIME_DIR` is one of the three scopes or
    lives under it (`<scope>/`, a whole path component, so a sibling such as `<runtime>-old` never
    matches), and its argv carries `__daemon`, `__supervise` or a `slipfork-world-init` helper. The
    system unit runs under `/run/user/<uid>`, which is in no scope, and an installed `/usr/bin` or
    `/usr/local/bin` slipfork is refused by argv[0] outright.

    Each victim gets one `reaped lab daemon pid N (runtime R, state S)` line before it is stopped;
    R and S are the `XDG_RUNTIME_DIR` and `XDG_STATE_HOME` parts under the scope they live in. The
    start-of-run summary names the owners of the leaks an earlier run left. With `end_of_run` every
    victim is a leak of this run's suites: the summary names their owners and the script exits 1, so
    the run is red. A survivor of SIGKILL is one line with its next step. Runs as root over SSH,
    before the store reset and again after the suites, because a live daemon holds the store the
    reset deletes.
    """
    if end_of_run:
        leak_summary = (
            'echo "slipfork: $count lab daemon(s) leaked by this run\'s suites: $labels; '
            'next: fix the owning suite\'s teardown" >&2'
        )
        report_sink = " >&2"
        leak_exit = '[ "$count" -eq 0 ] || exit 1'
    else:
        leak_summary = (
            'echo "slipfork: reaped $count lab daemon(s) left by an earlier run: $labels"'
        )
        report_sink = ""
        leak_exit = ""
    # `cat ... 2>/dev/null` keeps a process that exits mid-scan from logging a read error.
    return f"""set -u
runtime={sh_quote(runtime)}
test_root={sh_quote(test_root)}
live_runtime={sh_quote(live_runtime)}
proc_alive() {{ s=$(sed 's/^.*) //' "/proc/$1/stat" 2>/dev/null | cut -c1); [ -n "$s" ] && [ "$s" != Z ]; }}
lab_pids() {{
  for envf in /proc/[0-9]*/environ; do
    pid=${{envf#/proc/}}; pid=${{pid%/environ}}
    cat "$envf" 2>/dev/null | tr '\\0' '\\n' |
      grep -qE "^XDG_RUNTIME_DIR=($runtime|$test_root|$live_runtime)(/|\\$)" || continue
    argv=$(cat "/proc/$pid/cmdline" 2>/dev/null | tr '\\0' '\\n') || continue
    case "$(printf '%s\\n' "$argv" | sed -n 1p)" in
      /usr/bin/slipfork|/usr/local/bin/slipfork) continue ;;
    esac
    printf '%s\\n' "$argv" |
      grep -qE '^(__daemon|__supervise)$|(^|/)slipfork-world-init$' || continue
    echo "$pid"
  done
}}
suffix_of() {{
  case "$1" in
    '') echo "-" ;;
    "$runtime"|"$test_root"|"$live_runtime") echo "(base)" ;;
    "$runtime"/*) echo "${{1#"$runtime"/}}" ;;
    "$test_root"/*) echo "${{1#"$test_root"/}}" ;;
    "$live_runtime"/*) echo "${{1#"$live_runtime"/}}" ;;
    *) echo "$1" ;;
  esac
}}
owner_of() {{
  _env=$(tr '\\0' '\\n' < "/proc/$1/environ" 2>/dev/null)
  _rt=$(printf '%s\\n' "$_env" | sed -n 's/^XDG_RUNTIME_DIR=//p')
  _st=$(printf '%s\\n' "$_env" | sed -n 's/^XDG_STATE_HOME=//p')
  echo "runtime $(suffix_of "$_rt"), state $(suffix_of "$_st")"
}}
victims=$(lab_pids)
count=0
labels=""
report=""
for pid in $victims; do
  label=$(owner_of "$pid")
  count=$((count + 1))
  labels="${{labels:+$labels; }}$label"
  report="$report""slipfork: reaped lab daemon pid $pid ($label)
"
done
for pid in $victims; do kill -TERM "$pid" 2>/dev/null; done
i=0
while [ "$i" -lt 20 ]; do
  alive=""
  for pid in $victims; do proc_alive "$pid" && alive=1; done
  [ -z "$alive" ] && break
  sleep 0.1
  i=$((i + 1))
done
for pid in $victims; do
  proc_alive "$pid" && kill -9 "$pid" 2>/dev/null
done
if [ "$count" -gt 0 ]; then
  printf '%s' "$report"{report_sink}
  {leak_summary}
fi
survivors=$(lab_pids)
if [ -n "$survivors" ]; then
  pids=$(echo $survivors)
  echo "slipfork: $(echo $survivors | wc -w) lab daemon(s) survived SIGKILL (pids $pids); next: tools/do_vm.py ssh -- ps -fp $pids, inspect, then re-run tools/do_vm.py test" >&2
  exit 1
fi
{leak_exit}
"""


def render_sync_replace(
    tree: str = REMOTE_TREE,
    staging: str = REMOTE_STAGING,
    owner: str = f"{REMOTE_USER}:{REMOTE_USER}",
) -> str:
    """Swap the staged source into the tree, keep `target/`, and re-stamp every synced file.

    A synced file keeps its local mtime, which can be older than the artifacts this droplet built
    during an earlier sync, so cargo trusts a stale fingerprint (E0432/E0425). `touch` stamps each
    source with the droplet's own clock, so the workspace crates rebuild while the registry
    dependencies in `target/` stay cached. `target/` is pruned, so its artifacts keep their times.
    """
    return (
        "set -e; "
        f"rm -rf {staging}/target; "
        f"if [ -d {tree}/target ]; then mv {tree}/target {staging}/target; fi; "
        f"rm -rf {tree}; mv {staging} {tree}; "
        f"find {tree} -path {tree}/target -prune -o -type f -exec touch {{}} +; "
        f"chown -R {owner} {tree}"
    )


def render_store_reset(config: ProvisionConfig = PROVISION) -> str:
    """Delete the suite store so every run starts from a cold image cache.

    The suites' `SLIPFORK_TEST_ROOT` is the Btrfs mount root, so the store is
    `<mount>/.slipfork-store`; a warm one turns an expected `from:` pull into `cached` and
    silently changes what `critical_status_live` asserts. `product install` leaves a per-user
    `slipfork` unit running that shares the store, so that unit is stopped first; suites boot
    their own isolated daemons.

    Only subvolumes strictly inside the store are deleted: they are listed from the store root,
    filtered by `store_subvolume_scope_awk`, and deleted deepest-first, each one made writable
    with `btrfs property set -ts <path> ro false` before `btrfs subvolume delete <path>`. Any
    failure exits loudly with the path. Plain files are removed with `rm -rf` only after a
    `find -inum 256` check (btrfs subvolume roots) proves no subvolume remains in the store.
    """
    store_rel = STORE_DIRNAME
    root = sh_quote(config.test_root)
    store = sh_quote(f"{config.test_root}/{store_rel}")
    user = sh_quote(config.remote_user)
    home = sh_quote(config.remote_home)
    rel = sh_quote(store_rel)
    scope = sh_quote(store_subvolume_scope_awk())
    # After the wipe: the store reset stopped the unit, so bring it back on the synced binary.
    start_unit = user_unit_steps("the store reset", start=True)
    return f"""\
set -eu
root={root}
store={store}
user={user}
home={home}
if [ -e "$store" ]; then
  _uid=$(id -u "$user" 2>/dev/null || true)
  runuser -u "$user" -- env HOME="$home" XDG_RUNTIME_DIR="/run/user/$_uid" \\
    DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$_uid/bus" \\
    systemctl --user stop slipfork >/dev/null 2>&1 || true
  if [ -d "$store" ]; then
    _subvols=$(cd "$store" && btrfs subvolume list -o .) || {{ echo "slipfork: could not list the subvolumes under $store; next: sudo btrfs subvolume list -o $store" >&2; exit 1; }}
    _paths=$(printf '%s\\n' "$_subvols" | awk -v rel={rel} {scope} | sort -r)
    while IFS= read -r _p; do
      [ -n "$_p" ] || continue
      _target="$root/$_p"
      btrfs property set -ts "$_target" ro false || {{ echo "slipfork: could not clear read-only on subvolume $_target; next: sudo btrfs property set -ts $_target ro false" >&2; exit 1; }}
      btrfs subvolume delete "$_target" || {{ echo "slipfork: could not delete subvolume $_target; next: sudo btrfs subvolume delete $_target" >&2; exit 1; }}
    done <<_SLIPFORK_SUBVOLS
$_paths
_SLIPFORK_SUBVOLS
  fi
  _nested=$(find "$store" -inum 256 -print -quit)
  if [ -n "$_nested" ]; then
    echo "slipfork: subvolume $_nested survived the store reset; next: sudo btrfs subvolume delete $_nested" >&2
    exit 1
  fi
  rm -rf "$store"
fi
if [ -e "$store" ]; then
  echo "slipfork: could not delete the warm store $store; next: sudo find $store -inum 256 -print" >&2
  exit 1
fi
echo "cold store $store"
{start_unit}"""


def render_demo_seed(config: ProvisionConfig = PROVISION, rev: str = "local") -> str:
    """Refresh or seed the demo checkout from the tracked template, as one Git commit.

    A stamped demo is refreshed on every `sync`: its tracked files are replaced with the
    template's, while ignored state (`.git`, `.slipfork/`, `.venv/`, `node_modules/`, `build/`,
    `.pnpm-store/`, …) is preserved and never deleted. A directory that exists without the stamp
    is somebody's work: it fails closed and names the path instead of copying over it. The commit
    is `sync <rev>` with the pinned author/committer identity, so `git status --porcelain` is
    empty afterwards.
    """
    git = (
        f"runuser -u {sh_quote(config.remote_user)} -- env HOME={sh_quote(config.remote_home)} "
        "GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 "
        f"GIT_AUTHOR_NAME={sh_quote(config.demo_git_name)} "
        f"GIT_AUTHOR_EMAIL={sh_quote(config.demo_git_email)} "
        f"GIT_COMMITTER_NAME={sh_quote(config.demo_git_name)} "
        f"GIT_COMMITTER_EMAIL={sh_quote(config.demo_git_email)} "
        f'git -C "$_demo"'
    )
    template = sh_quote(f"{config.remote_tree}/{config.demo_template}")
    return f"""\
set -euo pipefail
_demo={sh_quote(config.remote_demo)}
_stamp="$_demo/.git/{config.demo_stamp}"
_template={template}
if [ -e "$_demo" ] && [ ! -f "$_stamp" ]; then
  echo "slipfork: $_demo exists but carries no $_stamp; move it aside and re-run 'tools/do_vm.py sync'" >&2
  exit 1
fi
if [ ! -d "$_template" ]; then
  echo "demo     skipped (no tracked template at $_template; author it to seed the demo)"
  exit 0
fi
if [ ! -f "$_stamp" ]; then
  install -d -o {sh_quote(config.remote_user)} -g {sh_quote(config.remote_user)} -m 755 "$_demo"
  {git} init --quiet --initial-branch=main
fi
{git} ls-files -z | (cd "$_demo" && xargs -0 -r rm -f --)
cp -a "$_template"/. "$_demo"/
chown -R {sh_quote(config.remote_user)}:{sh_quote(config.remote_user)} "$_demo"
{git} config user.name {sh_quote(config.demo_git_name)}
{git} config user.email {sh_quote(config.demo_git_email)}
{git} add --all
if ! {git} diff --cached --quiet; then
  {git} commit --quiet --message {sh_quote(f"sync {rev}")}
fi
printf 'refreshed by tools/do_vm.py sync\\n' > "$_stamp"
chown {sh_quote(config.remote_user)}:{sh_quote(config.remote_user)} "$_stamp"
echo "demo     synced $_demo (sync {rev})"
"""
