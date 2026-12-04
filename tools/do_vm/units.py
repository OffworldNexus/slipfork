"""Bash renderers for the owner's `slipfork.service` user unit."""

from __future__ import annotations

from do_vm.config import ProvisionConfig, PROVISION
from do_vm.shell import sh_quote


# The package's user unit runs `/usr/bin/slipfork __daemon`, and `daemon install` is not a verb of
# this build, so nothing else retargets it. Sync writes a drop-in in the suite user's own unit
# directory (systemd reads it after the package unit) that runs the binary this sync installed.
USER_UNIT_DROPIN_DIR = ".config/systemd/user/slipfork.service.d"

USER_UNIT_DROPIN_NAME = "10-do-vm-exec.conf"

USER_UNIT_DROPIN_BODY = """# Written by tools/do_vm.py sync: the user unit runs the binary that sync installed.
[Service]
ExecStart=
ExecStart=@EXE@ __daemon
"""

# The effective ExecStart is the last `ExecStart=` that `systemctl --user cat` prints: the drop-in's
# empty `ExecStart=` resets the package's, so the line after it is the one systemd runs.
USER_UNIT_EXEC_CHECK = """effective=$(u cat slipfork | grep '^ExecStart=' | tail -n 1)
[ "$effective" = "ExecStart=$exe __daemon" ] || {
  echo "slipfork: slipfork.service runs '${effective#ExecStart=}', not $exe __daemon; next: systemctl --user cat slipfork (as $user), then remove the stale unit copy" >&2
  exit 1
}
"""

USER_UNIT_SYNC_SCRIPT = """set -u
user=@USER@
home=@HOME@
exe=@EXE@
uid=$(id -u "$user") || { echo "slipfork: no account $user; next: tools/do_vm.py up" >&2; exit 1; }
runtime=/run/user/$uid
u() {
  runuser -u "$user" -- env HOME="$home" XDG_RUNTIME_DIR="$runtime" \\
    DBUS_SESSION_BUS_ADDRESS="unix:path=$runtime/bus" systemctl --user "$@"
}
proc_alive() { s=$(sed 's/^.*) //' "/proc/$1/stat" 2>/dev/null | cut -c1); [ -n "$s" ] && [ "$s" != Z ]; }
# Linger keeps the user manager (and its bus) up across logouts; the bus must exist before use.
loginctl enable-linger "$user" || { echo "slipfork: cannot enable linger for $user; next: loginctl enable-linger $user" >&2; exit 1; }
systemctl start "user@$uid.service" || { echo "slipfork: cannot start user@$uid.service; next: systemctl start user@$uid.service" >&2; exit 1; }
i=0
until [ -S "$runtime/bus" ]; do
  [ "$i" -lt 100 ] || { echo "slipfork: no user bus at $runtime/bus; next: loginctl enable-linger $user && systemctl start user@$uid.service" >&2; exit 1; }
  sleep 0.1; i=$((i + 1))
done
dropin_dir="$home/@DROPIN_DIR@"
runuser -u "$user" -- install -d -m 755 "$dropin_dir" || { echo "slipfork: cannot create $dropin_dir as $user; next: sudo chown -R $user: $home/.config" >&2; exit 1; }
runuser -u "$user" -- sh -c 'cat > "$1"' sh "$dropin_dir/@DROPIN_NAME@" <<'SLIPFORK_EXEC'
@DROPIN@SLIPFORK_EXEC
u daemon-reload || { echo "slipfork: systemctl --user daemon-reload failed as $user; next: loginctl enable-linger $user" >&2; exit 1; }
@EXEC_CHECK@
# A daemon this sync did not start, still serving the runtime lock, would make the unit fail on
# start: SIGTERM only (the daemon's own exit path), never SIGKILL, and only for this exact binary.
main=$(u show -p MainPID --value slipfork 2>/dev/null) || main=0
strays=""
for envf in /proc/[0-9]*/environ; do
  pid=${envf#/proc/}; pid=${pid%/environ}
  [ "$pid" = "$main" ] && continue
  tr '\\0' '\\n' < "$envf" 2>/dev/null | grep -qx "XDG_RUNTIME_DIR=$runtime" || continue
  argv=$(tr '\\0' '\\n' < "/proc/$pid/cmdline" 2>/dev/null) || continue
  [ "$(printf '%s\\n' "$argv" | sed -n 1p)" = "$exe" ] || continue
  [ "$(printf '%s\\n' "$argv" | sed -n 2p)" = __daemon ] || continue
  strays="$strays $pid"
done
for pid in $strays; do
  echo "slipfork: stopping $pid ($exe __daemon, not slipfork.service) to free the runtime lock" >&2
  kill -TERM "$pid" 2>/dev/null || true
done
i=0
while :; do
  alive=""
  for pid in $strays; do proc_alive "$pid" && alive="$alive $pid"; done
  [ -z "$alive" ] && break
  [ "$i" -lt 100 ] || { echo "slipfork: $exe __daemon pid(s)$alive ignored SIGTERM for 10 s; next: kill -TERM$alive, then re-run tools/do_vm.py sync" >&2; exit 1; }
  sleep 0.1; i=$((i + 1))
done
u enable slipfork || { echo "slipfork: cannot enable slipfork.service as $user; next: loginctl enable-linger $user" >&2; exit 1; }
u restart slipfork || { echo "slipfork: cannot restart slipfork.service; next: journalctl --user -u slipfork -n 20 (as $user)" >&2; exit 1; }
i=0
until u is-active --quiet slipfork; do
  [ "$i" -lt 150 ] || { echo "slipfork: slipfork.service is not active; next: journalctl --user -u slipfork -n 20 (as $user), then re-run tools/do_vm.py sync" >&2; exit 1; }
  sleep 0.1; i=$((i + 1))
done
# Restart=on-failure hides a daemon that dies right after start: active must hold after a settle.
sleep 2
u is-active --quiet slipfork || { echo "slipfork: slipfork.service went inactive after start; next: journalctl --user -u slipfork -n 20 (as $user)" >&2; exit 1; }
echo "slipfork.service active: main pid $(u show -p MainPID --value slipfork 2>/dev/null) runs $exe __daemon"
"""


def render_user_unit_sync(config: ProvisionConfig = PROVISION) -> str:
    """Point the suite user's `slipfork.service` at the installed binary, then fail closed unless active.

    The package's unit runs `/usr/bin/slipfork`, a stale copy after an upgrade: the drop-in makes the
    unit run this sync's binary, a stray daemon holding the runtime lock is stopped first, and the
    unit's ExecStart and `is-active` are checked with `systemctl --user` under the user's runtime.
    """
    exe = f"{config.install_bin_dir}/slipfork"
    return (
        USER_UNIT_SYNC_SCRIPT.replace("@EXEC_CHECK@", USER_UNIT_EXEC_CHECK)
        .replace("@USER@", sh_quote(config.remote_user))
        .replace("@HOME@", sh_quote(config.remote_home))
        .replace("@EXE@", sh_quote(exe))
        .replace("@DROPIN_DIR@", USER_UNIT_DROPIN_DIR)
        .replace("@DROPIN_NAME@", USER_UNIT_DROPIN_NAME)
        .replace("@DROPIN@", USER_UNIT_DROPIN_BODY.replace("@EXE@", exe))
    )


# The shell prelude every user-unit step shares: `_u` runs `systemctl --user` as the suite user under
# that user's own runtime dir and bus. The caller defines `user` and `home`.
USER_UNIT_PRELUDE = """_suid=$(id -u "$user") || { echo "slipfork: no account $user; next: tools/do_vm.py up" >&2; exit 1; }
_sruntime=/run/user/$_suid
_u() {
  runuser -u "$user" -- env HOME="$home" XDG_RUNTIME_DIR="$_sruntime" \\
    DBUS_SESSION_BUS_ADDRESS="unix:path=$_sruntime/bus" systemctl --user "$@"
}
"""

USER_UNIT_START = """_u start slipfork || { echo "slipfork: cannot start slipfork.service as $user after @AFTER@; next: sudo -iu $user systemctl --user start slipfork" >&2; exit 1; }
"""

# `is-active` must print exactly `active`: the unit's own state, not an rc that a dead daemon can fake.
USER_UNIT_ACTIVE_CHECK = """_sstate=$(_u is-active slipfork 2>/dev/null) || true
[ "$_sstate" = active ] || { echo "slipfork: the per-user slipfork.service is not active after @AFTER@; next: sudo -iu $user systemctl --user start slipfork" >&2; exit 1; }
echo "slipfork.service active after @AFTER@: $_sstate"
"""


def user_unit_steps(after: str, *, start: bool) -> str:
    """The shell steps that (optionally) start `slipfork.service` and require it `active`.

    `after` names the step in the failure line; the rendered script must define `user` and `home`.
    """
    steps = (
        USER_UNIT_PRELUDE + (USER_UNIT_START if start else "") + USER_UNIT_ACTIVE_CHECK
    )
    return steps.replace("@AFTER@", after)


def render_user_unit_active(after: str, config: ProvisionConfig = PROVISION) -> str:
    """Fail closed unless the suite user's `slipfork.service` is `active` right now (no start)."""
    return (
        f"set -u\nuser={sh_quote(config.remote_user)}\nhome={sh_quote(config.remote_home)}\n"
        + user_unit_steps(after, start=False)
    )
