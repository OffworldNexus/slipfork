"""`do_vm.py reap` on a real disk tree: real bash runs the very script the VM would run."""

from __future__ import annotations

import contextlib
import hashlib
import io
import os
import pwd
import re
import shlex
import shutil
import stat
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

from do_vm_support import REPO_ROOT  # noqa: F401  (also puts tools/ on sys.path for `do_vm`)

from do_vm.cli import build_parser
from do_vm.config import HarnessError
from do_vm.reap_report import (
    DiskUse,
    ReapReport,
    ReapRow,
    parse_reap_output,
    render_table,
)
from do_vm.reap_script import render_reap_script

HOUR = 3600
PAYLOAD_BYTES = 4096
NOW_NANOS = (
    "1700000000000000000"  # a 19-digit nanosecond tail, as the current suites write
)

OLD_MATCHES = (
    "heads4242-0a1b2c3d",  # legacy joined heads
    "heads-4242-1700000000000000001",  # current heads
    ".state-4242-heads",  # heads state dir
    "handover-install-4242-0a1b2c3d",  # legacy install dir, with a read-only nested dir
    "handover-4242-0a1b2c3d",  # legacy handover
    "mv-b-4242-0a1b2c3d",
    "sock-4242-1700000000000000002",
    "ra-c-4242-0a1b2c3d",  # legacy root-adopt sandbox
    "prompt-4242-0a1b2c3d",
)

SURVIVORS = (
    "home-slipfork",  # sibling, not a scratch name
    "m3252-private",  # sibling, not a scratch name
    ".slipfork-store",  # protected
    ".live",  # protected
    "status-4242-1700000000000000003",  # matching but young (1 h old)
    "ra-4242-1700000000000000004",  # matching, old, but a process has it as its cwd
    "ra-c-4242-feedface",  # symlink with a matching name, target below
    "keep-target",  # the symlink's target
)


def set_age(path: Path, hours: float) -> None:
    stamp = time.time() - hours * HOUR
    os.utime(path, (stamp, stamp))


def unlock_tree(root: Path) -> None:
    """Test cleanup: make every directory walkable again so the tree can always be removed."""
    for dirpath, dirnames, _ in os.walk(root):
        for name in dirnames:
            with contextlib.suppress(OSError):
                os.chmod(Path(dirpath) / name, 0o755)
        with contextlib.suppress(OSError):
            os.chmod(dirpath, 0o755)


def describe(path: Path) -> tuple:
    info = path.lstat()
    if path.is_symlink():
        kind: tuple = ("link", os.readlink(path))
    elif path.is_dir():
        kind = ("dir",)
    else:
        kind = ("file", hashlib.sha256(path.read_bytes()).hexdigest())
    return (kind, stat.S_IMODE(info.st_mode), info.st_size, info.st_mtime_ns)


def snapshot(root: Path) -> dict[str, tuple]:
    """Every entry under `root` (and `root` itself): kind, content hash, mode, size and mtime."""
    entries = {".": describe(root)}
    for dirpath, dirnames, filenames in os.walk(root):
        for name in dirnames + filenames:
            path = Path(dirpath) / name
            entries[path.relative_to(root).as_posix()] = describe(path)
    return entries


class ReapTreeCase(unittest.TestCase):
    """A throwaway volume under /var/tmp (disk, never RAM /tmp) that the reap script runs against."""

    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory(dir="/var/tmp")
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name) / "volume"
        self.root.mkdir()
        self.addCleanup(unlock_tree, self.root)
        self.owner = pwd.getpwuid(os.geteuid()).pw_name

    def make(self, name: str, hours: float = 48) -> Path:
        path = self.root / name
        path.mkdir()
        (path / "payload.bin").write_bytes(b"x" * PAYLOAD_BYTES)
        set_age(path, hours)
        return path

    def script(
        self,
        *,
        hours: float = 12,
        max_entries: int = 50,
        apply: bool = False,
        owner: str | None = None,
    ) -> str:
        return render_reap_script(
            root=str(self.root),
            owner=owner or self.owner,
            older_than_hours=int(hours),
            max_entries=max_entries,
            apply=apply,
        )

    def run_argv(self, argv: list[str], env: dict[str, str] | None = None):
        return subprocess.run(
            argv,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            check=False,
            env=env,
        )

    def run_bash(self, script: str, env: dict[str, str] | None = None):
        """Run the rendered script as the transport does: one `bash -c` operand, stdin closed."""
        return self.run_argv(["bash", "-c", script], env=env)

    def reap(
        self,
        *,
        hours: float = 12,
        max_entries: int = 50,
        apply: bool = False,
        owner: str | None = None,
    ) -> ReapReport:
        proc = self.run_bash(
            self.script(hours=hours, max_entries=max_entries, apply=apply, owner=owner)
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        return parse_reap_output(proc.stderr, root=str(self.root))

    def build_fixture(self) -> None:
        for name in OLD_MATCHES:
            if name != "handover-install-4242-0a1b2c3d":
                self.make(name)
        install = self.make("handover-install-4242-0a1b2c3d", hours=48)
        read_only = install / "ro"
        read_only.mkdir()
        (read_only / "inside.bin").write_bytes(b"y" * PAYLOAD_BYTES)
        os.chmod(read_only, 0o555)
        set_age(install, 48)
        for name in ("home-slipfork", "m3252-private", ".slipfork-store", ".live"):
            self.make(name)
        self.make("status-4242-1700000000000000003", hours=1)
        self.make("ra-4242-1700000000000000004")
        self.make("keep-target")
        os.symlink("keep-target", self.root / "ra-c-4242-feedface")

    def names(self) -> list[str]:
        return sorted(entry.name for entry in self.root.iterdir())

    def why_of(self, report: ReapReport) -> dict[str, str]:
        return {Path(row.path).name: row.why for row in report.rows}


class DryRunTests(ReapTreeCase):
    def test_dry_run_changes_nothing_and_lists_old_matches_as_remove(self) -> None:
        self.build_fixture()
        before = snapshot(self.root)

        report = self.reap(apply=False)

        self.assertEqual(
            snapshot(self.root), before, "a dry run must not touch the tree"
        )
        actions = {Path(row.path).name: row.action for row in report.rows}
        for name in OLD_MATCHES:
            self.assertEqual(
                actions.get(name), "remove", f"`{name}` should be a remove"
            )
        self.assertEqual(
            report.ignored,
            5,
            "home-slipfork, m3252-private, .slipfork-store, .live and keep-target",
        )
        self.assertFalse(report.applied)
        # No process holds `ra-…4` here, so the dry run lists it too: it is the tenth remove.
        self.assertEqual(report.count, len(OLD_MATCHES) + 1)
        table = render_table(report, color=False)
        self.assertIn("dry-run: 10 entries", table)
        self.assertIn("re-run with --apply", table)
        self.assertNotIn("\x1b[", table)


class ApplyTests(ReapTreeCase):
    def test_apply_removes_exactly_the_old_matches_and_keeps_every_survivor(
        self,
    ) -> None:
        self.build_fixture()
        target = self.root / "ra-4242-1700000000000000004"
        busy = subprocess.Popen(["sleep", "60"], cwd=target)
        # Cleanups run last-in first-out: wait is registered first, so kill runs before it.
        self.addCleanup(busy.wait)
        self.addCleanup(busy.kill)

        report = self.reap(apply=True)

        self.assertEqual(
            self.names(), sorted(SURVIVORS), "exactly the old matches are gone"
        )
        self.assertEqual(
            os.readlink(self.root / "ra-c-4242-feedface"),
            "keep-target",
            "a symlink is never followed or removed",
        )
        self.assertTrue((self.root / "keep-target" / "payload.bin").is_file())
        actions = {Path(row.path).name: row.action for row in report.rows}
        self.assertEqual(actions["ra-4242-1700000000000000004"], "skip")
        self.assertEqual(actions["ra-c-4242-feedface"], "skip")
        why = self.why_of(report)
        self.assertIn("in use", why["ra-4242-1700000000000000004"])
        self.assertIn("symlink", why["ra-c-4242-feedface"])
        self.assertIn("too young", why["status-4242-1700000000000000003"])
        self.assertEqual(report.count, len(OLD_MATCHES))
        self.assertGreaterEqual(report.freed, PAYLOAD_BYTES * len(OLD_MATCHES))
        self.assertTrue(report.applied)
        self.assertIsNotNone(report.after)
        self.assertIn(
            f"removed {len(OLD_MATCHES)} entries", render_table(report, color=False)
        )

    def test_progress_streams_on_stderr_beside_the_records(self) -> None:
        self.make(f"ctxoverlay-4242-{NOW_NANOS}5")
        proc = self.run_bash(self.script(apply=True))
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("[1/3] scanning", proc.stderr)
        self.assertIn("[3/3] removing 1", proc.stderr)
        records = [
            line for line in proc.stderr.splitlines() if line.startswith("reap\t")
        ]
        self.assertTrue(
            any(line.startswith("reap\trow\tremove\t") for line in records), records
        )
        self.assertTrue(all(not line.startswith("[") for line in records))

    def test_cap_removes_the_oldest_first_and_reports_the_rest(self) -> None:
        for index, hours in enumerate((100, 90, 80, 70), start=1):
            self.make(f"oci-4242-100000000000000000{index}", hours=hours)

        report = self.reap(max_entries=2, apply=True)

        self.assertEqual(
            self.names(),
            ["oci-4242-1000000000000000003", "oci-4242-1000000000000000004"],
        )
        self.assertEqual(report.count, 2)
        why = self.why_of(report)
        self.assertEqual(why["oci-4242-1000000000000000003"], "cap reached (--max 2)")
        self.assertEqual(why["oci-4242-1000000000000000004"], "cap reached (--max 2)")

    def test_the_age_gate_uses_the_default_twelve_hours_as_a_boundary(self) -> None:
        self.make(f"ctxoverlay-4242-{NOW_NANOS}11", hours=11)
        self.make(f"ctxoverlay-4242-{NOW_NANOS}13", hours=13)

        report = self.reap(hours=12, apply=True)

        self.assertEqual(self.names(), [f"ctxoverlay-4242-{NOW_NANOS}11"])
        why = self.why_of(report)
        self.assertIn("too young", why[f"ctxoverlay-4242-{NOW_NANOS}11"])
        self.assertEqual(report.count, 1)

    def test_a_wrong_owner_is_skipped_and_kept(self) -> None:
        foreign = self.make(f"ctxoverlay-4242-{NOW_NANOS}6")

        report = self.reap(apply=True, owner="not-the-fixture-owner")

        self.assertTrue(foreign.is_dir(), "an entry owned by another user must survive")
        self.assertIn("wrong owner", self.why_of(report)[foreign.name])
        self.assertEqual(report.count, 0)

    def test_a_protected_name_is_never_removed_even_when_a_pattern_matches(
        self,
    ) -> None:
        name = f"ctxoverlay-4242-{NOW_NANOS}7"
        kept = self.make(name)
        script = self.script(apply=True)
        protected_line = re.sub(
            r"^protected=\(.*\)$",
            "protected=(" + shlex.quote(name) + ")",
            script,
            count=1,
            flags=re.M,
        )
        self.assertNotEqual(
            protected_line, script, "the protected header must be replaced"
        )

        proc = self.run_bash(protected_line)

        self.assertEqual(proc.returncode, 0, proc.stderr)
        report = parse_reap_output(proc.stderr, root=str(self.root))
        self.assertTrue(kept.is_dir(), "a protected name must survive")
        self.assertEqual(self.why_of(report)[name], "protected name")


class MountTests(ReapTreeCase):
    def test_a_mount_point_and_a_mount_below_an_entry_are_left_alone(self) -> None:
        unshare = shutil.which("unshare")
        if unshare is None:
            self.skipTest(
                "unshare is not installed; the mount case needs a user+mount namespace"
            )
        point = self.make(f"ra-4242-{NOW_NANOS}9")
        below = self.make(f"status-4242-{NOW_NANOS}8")
        (below / "inner").mkdir()
        set_age(below, 48)
        stamp = int(time.time() - 48 * HOUR)
        # Inside a fresh user+mount namespace: a sentinel first (so a namespace that cannot be
        # created is told apart from a real failure), then tmpfs on the point and under the second
        # entry, each re-dated, then the reap as `bash -c` (the same operand the transport uses).
        prelude = (
            "echo SF-NS-READY; set -e; "
            'mount -t tmpfs -o size=1m tmpfs "$1"; touch -d "@$3" "$1"; '
            'mount -t tmpfs -o size=1m tmpfs "$2"; touch -d "@$3" "$2"; '
            'exec bash -c "$4"'
        )
        # `--map-root-user`: mount(8) insists on euid 0; the tree's files then show as `root`.
        argv = [
            unshare,
            "--user",
            "--map-root-user",
            "--mount",
            "--",
            "bash",
            "-c",
            prelude,
            "reap",
            str(point),
            str(below / "inner"),
            str(stamp),
            render_reap_script(
                root=str(self.root), owner="root", older_than_hours=12, apply=True
            ),
        ]
        proc = self.run_argv(argv)
        if "SF-NS-READY" not in proc.stdout:
            self.skipTest(
                f"no user+mount namespace on this host: {proc.stderr.strip() or 'unshare failed'}"
            )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        report = parse_reap_output(proc.stderr, root=str(self.root))

        why = self.why_of(report)
        self.assertEqual(why[point.name], "mount point")
        self.assertEqual(why[below.name], "mount below it")
        self.assertTrue(point.is_dir())
        self.assertTrue(below.is_dir())
        self.assertEqual(report.count, 0)


class FailClosedTests(ReapTreeCase):
    def test_an_unreadable_mount_table_removes_nothing(self) -> None:
        bin_dir = Path(self._tmp.name) / "failing-bin"
        bin_dir.mkdir()
        fake = bin_dir / "findmnt"
        fake.write_text("#!/bin/sh\nexit 1\n", encoding="utf-8")
        fake.chmod(0o755)
        first = self.make(f"ctxoverlay-4242-{NOW_NANOS}21")
        second = self.make(f"oci-4242-{NOW_NANOS}22")
        env = {**os.environ, "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}"}

        proc = self.run_bash(self.script(apply=True), env=env)

        self.assertEqual(proc.returncode, 0, proc.stderr)
        report = parse_reap_output(proc.stderr, root=str(self.root))
        why = self.why_of(report)
        self.assertEqual(why[first.name], "mount table unreadable")
        self.assertEqual(why[second.name], "mount table unreadable")
        self.assertTrue(first.is_dir() and second.is_dir(), "nothing may be removed")
        self.assertEqual(report.count, 0)


class ScriptContractTests(unittest.TestCase):
    def test_the_rendered_script_quotes_every_parameter(self) -> None:
        script = render_reap_script(
            root="/var/lib/slipfork", owner="slipfork", apply=False
        )
        self.assertIn("root=/var/lib/slipfork\n", script)
        self.assertIn("owner=slipfork\n", script)
        hostile = render_reap_script(root="/x y;rm -rf /", owner="a'b", apply=True)
        self.assertIn(f"root={shlex.quote('/x y;rm -rf /')}\n", hostile)
        self.assertIn(f"owner={shlex.quote(chr(97) + chr(39) + 'b')}\n", hostile)

    def test_the_script_pins_the_c_locale_before_anything_else(self) -> None:
        script = render_reap_script(root="/var/lib/slipfork", owner="slipfork")
        self.assertLess(script.index("regexes=("), script.index("export LC_ALL=C"))
        self.assertLess(script.index("export LC_ALL=C"), script.index("cd / ||"))

    def test_a_missing_root_fails_closed_with_a_next_step(self) -> None:
        proc = subprocess.run(
            [
                "bash",
                "-c",
                render_reap_script(
                    root="/var/tmp/no-such-volume-xyz", owner="slipfork"
                ),
            ],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(proc.returncode, 1)
        self.assertIn("is not a directory; next: tools/do_vm.py status", proc.stderr)

    def test_a_report_with_no_summary_refuses_to_look_like_a_clean_run(self) -> None:
        with self.assertRaises(HarnessError):
            parse_reap_output("reap\trow\tskip\t1\t2\tslipfork\tyoung\t/x\n", root="/x")

    def test_the_help_states_the_dry_run_default_and_the_rules(self) -> None:
        parser = build_parser(Path.home())
        out = io.StringIO()
        with contextlib.redirect_stdout(out), self.assertRaises(SystemExit):
            parser.parse_args(["reap", "--help"])
        text = out.getvalue()
        for needle in ("--older-than", "--max", "--apply", "dry-run", "symlink"):
            self.assertIn(needle, text)
        args = parser.parse_args(["reap", "--older-than", "3", "--max", "2", "--apply"])
        self.assertEqual((args.older_than, args.max, args.apply), (3, 2, True))
        defaults = parser.parse_args(["reap"])
        self.assertEqual(
            (defaults.older_than, defaults.max, defaults.apply), (12, 50, False)
        )


class TableTests(unittest.TestCase):
    def test_columns_are_measured_on_visible_text_and_colour_is_opt_in(self) -> None:
        report = ReapReport(
            root="/var/lib/slipfork",
            applied=False,
            rows=(
                ReapRow(
                    "remove",
                    100 * HOUR,
                    5 * 1024**3,
                    "slipfork",
                    "heads",
                    "/v/heads4242-0a1b2c3d",
                ),
                ReapRow(
                    "skip",
                    3 * HOUR,
                    12,
                    "slipfork",
                    "too young (3 h old, needs 12 h)",
                    "/v/status-4242-1700000000000000003-long-tail",
                ),
            ),
            count=1,
            freed=5 * 1024**3,
            before=DiskUse(100 * 1024**3, 88 * 1024**3, 12 * 1024**3),
            after=None,
            ignored=4,
            other_work=("/mnt/sf-m1",),
            stopped=None,
        )
        plain = render_table(report, color=False).splitlines()
        self.assertNotIn("\x1b[", "\n".join(plain))
        header = plain[1]
        self.assertTrue(header.startswith("PATH"))
        self.assertEqual(plain[2].index("5.0 GiB"), header.index("SIZE"))
        coloured = render_table(report, color=True)
        self.assertIn("\x1b[32mremove\x1b[0m", coloured)
        visible = re.sub(r"\x1b\[[0-9;]*m", "", coloured)
        self.assertEqual(visible, "\n".join(plain))
        self.assertIn("left alone: other work (/mnt/sf-m1)", plain)
        self.assertEqual(
            plain[-1],
            "dry-run: 1 entry (5.0 GiB) would be removed; re-run with --apply",
        )


if __name__ == "__main__":
    unittest.main()
