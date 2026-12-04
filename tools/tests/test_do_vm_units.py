"""User unit and sync-replace rendering: the drop-in, the active check, the restart order."""

from __future__ import annotations

import getpass
import os
import shutil
import subprocess
import tempfile
import unittest
from dataclasses import replace
from pathlib import Path

from do_vm_support import REPO_ROOT
from bin_scripts import _write_executable
from do_vm.config import PROVISION
from do_vm.render_lab import render_store_reset, render_sync_replace
from do_vm.units import USER_UNIT_DROPIN_BODY, USER_UNIT_DROPIN_NAME, USER_UNIT_EXEC_CHECK, render_user_unit_active, render_user_unit_sync, user_unit_steps


class SyncReplaceTests(unittest.TestCase):
    """The sync swap re-stamps every synced source newer than the kept artifacts (real disk, bash)."""

    def setUp(self) -> None:
        # Disk-backed scratch, not the RAM-backed default /tmp.
        self._tmp = tempfile.TemporaryDirectory(dir="/var/tmp")
        self.base = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def test_synced_sources_are_newer_than_the_kept_artifacts(self):
        old = 946684800  # 2000-01-01: older than any artifact a previous build left behind
        tree = self.base / "slipfork"
        staging = self.base / ".sync"
        artifact = tree / "target" / "debug" / "libslipfork.rlib"
        artifact.parent.mkdir(parents=True)
        artifact.write_text("built\n", encoding="utf-8")
        os.utime(artifact, (old, old))
        source = staging / "src" / "lib.rs"
        source.parent.mkdir(parents=True)
        source.write_text("pub fn f() {}\n", encoding="utf-8")
        os.utime(source, (old, old))
        # A staging `target/` that survived an earlier swap must not nest the kept artifacts.
        leftover = staging / "target" / "stale.rlib"
        leftover.parent.mkdir(parents=True)
        leftover.write_text("stale\n", encoding="utf-8")
        script = render_sync_replace(
            tree=str(tree), staging=str(staging), owner=f"{os.getuid()}:{os.getgid()}"
        )
        result = subprocess.run(
            ["bash", "-c", script], capture_output=True, text=True, check=False
        )
        assert result.returncode == 0, result.stderr
        synced = tree / "src" / "lib.rs"
        assert synced.read_text(encoding="utf-8") == "pub fn f() {}\n"
        assert artifact.stat().st_mtime == old, (
            "target/ artifacts must keep their times"
        )
        assert not (tree / "target" / "target").exists(), "artifacts were nested"
        assert synced.stat().st_mtime > artifact.stat().st_mtime


class UserUnitActiveTests(unittest.TestCase):
    """The store reset starts the unit after the wipe; the test tail requires it `active` (real bash)."""

    RUNUSER = """#!/bin/sh
# Drops `runuser -u <user> --` and runs the rest as the current account (the test machine's user).
while [ "$1" != -- ]; do shift; done
shift
exec "$@"
"""
    SYSTEMCTL = """#!/bin/sh
# Answers `is-active` from SCRIPT_UNIT_STATE; every other verb (start) succeeds.
case "$*" in
  *is-active*) echo "$SCRIPT_UNIT_STATE"; [ "$SCRIPT_UNIT_STATE" = active ] ;;
  *) exit 0 ;;
esac
"""

    def setUp(self) -> None:
        # Disk-backed scratch, not the RAM-backed default /tmp.
        self._tmp = tempfile.TemporaryDirectory(dir="/var/tmp")
        self.base = Path(self._tmp.name)
        self.bin_dir = self.base / "bin"
        self.bin_dir.mkdir()
        _write_executable(self.bin_dir / "runuser", self.RUNUSER)
        _write_executable(self.bin_dir / "systemctl", self.SYSTEMCTL)
        self.config = replace(
            PROVISION,
            remote_user=getpass.getuser(),
            remote_home=str(self.base),
        )

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def _run(self, script: str, state: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            ["bash", "-c", script],
            env={
                **os.environ,
                "PATH": f"{self.bin_dir}:{os.environ.get('PATH', '/usr/bin:/bin')}",
                "SCRIPT_UNIT_STATE": state,
            },
            capture_output=True,
            text=True,
            check=False,
        )

    def test_store_reset_renders_stop_then_wipe_then_start(self):
        script = render_store_reset(self.config)
        stop = script.index("systemctl --user stop slipfork")
        wipe = script.index('rm -rf "$store"')
        start = script.index("_u start slipfork")
        active = script.index("_sstate=$(_u is-active slipfork")
        assert stop < wipe < start < active
        assert (
            "is not active after the store reset; next: sudo -iu $user "
            "systemctl --user start slipfork"
        ) in script

    def test_the_test_tail_requires_an_active_unit_and_names_the_next_step(self):
        script = render_user_unit_active("test", self.config)
        assert "_u start slipfork" not in script, (
            "the test tail only checks; it never starts"
        )
        syntax = subprocess.run(
            ["bash", "-n"], input=script, capture_output=True, text=True, check=False
        )
        assert syntax.returncode == 0, syntax.stderr
        active = self._run(script, "active")
        assert active.returncode == 0, active.stderr
        assert "slipfork.service active after test: active" in active.stdout
        inactive = self._run(script, "inactive")
        assert inactive.returncode == 1
        assert (
            "the per-user slipfork.service is not active after test" in inactive.stderr
        )
        assert (
            f"next: sudo -iu {self.config.remote_user} systemctl --user start slipfork"
            in inactive.stderr
        )

    def test_the_store_reset_start_is_rc_checked_and_then_requires_active(self):
        steps = user_unit_steps("the store reset", start=True)
        script = (
            f"set -eu\nuser={self.config.remote_user}\nhome={self.config.remote_home}\n"
            + steps
        )
        started = self._run(script, "active")
        assert started.returncode == 0, started.stderr
        assert "slipfork.service active after the store reset: active" in started.stdout
        stopped = self._run(script, "inactive")
        assert stopped.returncode == 1
        assert "not active after the store reset" in stopped.stderr


class UserUnitExecStartTests(unittest.TestCase):
    """The ExecStart check reads real unit files: the packaged unit plus the sync drop-in."""

    SHIM = """#!/bin/sh
# Serves the fixture's real unit files the way `systemctl --user cat` prints them.
if [ "$2" = cat ]; then
  for f in "$UNIT_DIR/slipfork.service" "$UNIT_DIR"/slipfork.service.d/*.conf; do
    [ -f "$f" ] || continue
    echo "# $f"
    cat "$f"
  done
  exit 0
fi
exit 1
"""

    def setUp(self) -> None:
        # Disk-backed scratch, not the RAM-backed default /tmp.
        self._tmp = tempfile.TemporaryDirectory(dir="/var/tmp")
        self.base = Path(self._tmp.name)
        self.unit_dir = self.base / "systemd-user"
        (self.unit_dir / "slipfork.service.d").mkdir(parents=True)
        shutil.copyfile(
            REPO_ROOT / "packaging" / "systemd" / "slipfork.service",
            self.unit_dir / "slipfork.service",
        )
        self.bin_dir = self.base / "bin"
        self.bin_dir.mkdir()
        _write_executable(self.bin_dir / "systemctl", self.SHIM)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def _check(self) -> subprocess.CompletedProcess[str]:
        script = (
            'u() { systemctl --user "$@"; }\n'
            "exe=/usr/local/bin/slipfork\nuser=slipfork\n"
            + USER_UNIT_EXEC_CHECK
            + 'echo "exec ok: $effective"\n'
        )
        return subprocess.run(
            ["bash", "-c", script],
            env={
                **os.environ,
                "PATH": f"{self.bin_dir}:{os.environ.get('PATH', '/usr/bin:/bin')}",
                "UNIT_DIR": str(self.unit_dir),
            },
            capture_output=True,
            text=True,
            check=False,
        )

    def test_the_drop_in_points_the_unit_at_the_installed_binary(self):
        body = USER_UNIT_DROPIN_BODY.replace(
            "@EXE@", "/usr/local/bin/slipfork"
        )
        (
            self.unit_dir / "slipfork.service.d" / USER_UNIT_DROPIN_NAME
        ).write_text(body, encoding="utf-8")
        result = self._check()
        assert result.returncode == 0, result.stderr
        assert "exec ok: ExecStart=/usr/local/bin/slipfork __daemon" in result.stdout

    def test_the_packaged_unit_alone_fails_closed_and_names_the_stale_binary(self):
        result = self._check()
        assert result.returncode == 1, result.stdout
        assert "/usr/bin/slipfork __daemon" in result.stderr
        assert "not /usr/local/bin/slipfork __daemon" in result.stderr
        assert "next:" in result.stderr

    def test_sync_script_renders_the_drop_in_and_no_unrendered_placeholder(self):
        script = render_user_unit_sync()
        syntax = subprocess.run(
            ["bash", "-n"], input=script, capture_output=True, text=True, check=False
        )
        assert syntax.returncode == 0, syntax.stderr
        for placeholder in (
            "@USER@",
            "@EXE@",
            "@DROPIN@",
            "@EXEC_CHECK@",
            "@DROPIN_DIR@",
        ):
            assert placeholder not in script, placeholder
        assert "ExecStart=/usr/local/bin/slipfork __daemon" in script
        assert ".config/systemd/user/slipfork.service.d" in script


if __name__ == "__main__":
    unittest.main()
