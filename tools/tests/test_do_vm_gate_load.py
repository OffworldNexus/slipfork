"""The VM load gate: the load line and warning, and the orphaned busy-loop matcher on real `ps` rows.

The parser and matcher are pure: the pure tests feed them `ps`-shaped rows. One test feeds them the
rows of this machine's own `ps` next to a real spawned `sh -c 'while :; do :; done'` child, and the
flow tests run `suite` and `run-synced` through the harness with the scripted `ssh`.
"""

from __future__ import annotations

import os
import shutil
import signal
import subprocess
import unittest

from do_vm_support import HarnessCase, _droplet_state, _only
from do_vm.gate_load import (
    NO_ORPHANS_LINE,
    load_line,
    load_warning,
    orphan_busy_loop_pids,
    parse_load_probe,
    parse_process_row,
    reaped_line,
    render_busy_loop_kill,
    render_load_probe,
    survivors_of,
)
from do_vm.suite import live_suite_args

SUITE_ARGS = live_suite_args("slipfork", "critical_status_live")
LOOP = "sh -c while :; do :; done"


def ps_row(pid: int, ppid: int, user: str, etimes: int, args: str) -> str:
    """One row shaped like `ps -eww -o pid=,ppid=,user=,etimes=,args=` prints it."""
    return f"{pid:>7} {ppid:>7} {user:<8} {etimes:>8} {args}"


def orphan(
    pid: int = 4242, user: str = "root", etimes: int = 731, args: str = LOOP
) -> str:
    return ps_row(pid, 1, user, etimes, args)


class OrphanMatcherTests(unittest.TestCase):
    def test_a_root_loop_reparented_to_init_and_old_enough_is_killed(self):
        assert orphan_busy_loop_pids([orphan(4242, "root", 731)]) == [4242]

    def test_the_suite_user_owns_a_killable_loop_too(self):
        assert orphan_busy_loop_pids([orphan(5150, "slipfork", 900)]) == [5150]

    def test_ten_minutes_is_the_inclusive_boundary(self):
        assert orphan_busy_loop_pids([orphan(1, etimes=600)]) == [1]
        assert orphan_busy_loop_pids([orphan(1, etimes=599)]) == []

    def test_a_young_loop_is_kept(self):
        assert orphan_busy_loop_pids([orphan(7, etimes=30)]) == []

    def test_a_loop_whose_parent_is_not_init_is_kept(self):
        row = ps_row(4242, 4000, "root", 731, LOOP)
        assert orphan_busy_loop_pids([row]) == []

    def test_another_owner_is_kept(self):
        assert orphan_busy_loop_pids([orphan(9, user="remy")]) == []
        assert orphan_busy_loop_pids([orphan(9, user="daemon")]) == []

    def test_looser_or_other_commands_are_never_killed(self):
        for args in (
            "sh -c while :; do :; done; rm -rf /",
            "sh -c while :; do :; done extra",
            "bash -c while :; do :; done",
            "sh -c while :; do :; done ",
            "dash -c while :; do :; done",
            "sleep 600",
            "sh -c while true; do :; done",
            "xsh -c while :; do :; done",
        ):
            with self.subTest(args=args):
                assert orphan_busy_loop_pids([orphan(3, args=args)]) == [], args

    def test_the_quoted_form_ps_may_show_is_killed_too(self):
        assert orphan_busy_loop_pids(
            [orphan(8, args="sh -c 'while :; do :; done'")]
        ) == [8]

    def test_a_mixed_listing_kills_only_the_matching_pids(self):
        listing = [
            orphan(10, "root", 700),
            orphan(11, "root", 100),
            ps_row(12, 1, "root", 700, "sleep 600"),
            orphan(13, "slipfork", 2000, "sh -c 'while :; do :; done'"),
            "garbage row",
            "",
        ]
        assert orphan_busy_loop_pids(listing) == [10, 13]

    def test_malformed_rows_are_skipped_not_matched(self):
        assert parse_process_row("1 2 3") is None
        assert parse_process_row("x 1 root 700 sh -c while :; do :; done") is None
        assert orphan_busy_loop_pids(["", "   ", "1 1 root notanumber sh"]) == []

    def test_the_kill_script_names_only_the_given_integers(self):
        script = render_busy_loop_kill([101, 202])
        assert "kill -TERM 101 202" in script
        assert "for pid in 101 202;" in script


class LoadProbeTests(unittest.TestCase):
    PROBE = "\n".join(
        [
            "loadavg 8.01 6.00 4.00 3/410 98765",
            "nproc 4",
            "burner 4242 99.9 sh -c while :; do :; done",
            "burner 4243 60.0 sh -c while :; do :; done",
            "burner 77 12.5 /usr/bin/python3 -m slipfork",
            "burner 9 1.0 bash",
        ]
    )

    def test_loads_vcpus_and_the_top_three_burners_parse(self):
        snapshot = parse_load_probe(self.PROBE)
        assert (snapshot.one, snapshot.five, snapshot.fifteen) == (8.01, 6.0, 4.0)
        assert snapshot.vcpus == 4
        assert [b.pid for b in snapshot.burners] == [4242, 4243, 77]
        assert snapshot.burners[0].args == LOOP
        assert snapshot.burners[0].pcpu == 99.9

    def test_a_missing_loadavg_or_nproc_row_is_a_value_error(self):
        with self.assertRaises(ValueError):
            parse_load_probe("nproc 4\n")
        with self.assertRaises(ValueError):
            parse_load_probe("loadavg 1.00 1.00 1.00 1/2 3\n")
        with self.assertRaises(ValueError):
            parse_load_probe("")

    def test_the_threshold_is_strictly_above_twice_the_vcpus(self):
        at_limit = parse_load_probe("loadavg 8.00 1.00 1.00 1/2 3\nnproc 4\n")
        assert load_warning(at_limit) is None
        above = parse_load_probe(self.PROBE)
        warning = load_warning(above)
        assert warning is not None and warning.startswith("warning: ")
        assert "8.01" in warning and "above 2x 4 vCPUs" in warning
        assert "\n" not in warning

    def test_the_warning_names_the_top_three_burners_only(self):
        warning = load_warning(parse_load_probe(self.PROBE))
        assert warning is not None
        assert f"{LOOP} (pid 4242, 99.9% CPU)" in warning
        assert "(pid 4243, 60.0% CPU)" in warning
        assert "/usr/bin/python3 -m slipfork (pid 77, 12.5% CPU)" in warning
        assert "pid 9," not in warning

    def test_the_load_line_names_the_windows_and_the_vcpus(self):
        assert load_line(parse_load_probe(self.PROBE)) == (
            "vm load 8.01 6.00 4.00 (1/5/15 min), 4 vCPUs"
        )

    def test_one_vcpu_is_singular(self):
        line = load_line(parse_load_probe("loadavg 0 0 0 1/1 1\nnproc 1\n"))
        assert line.endswith("1 vCPU"), line

    def test_the_hold_end_lines_are_exact_and_one_line_each(self):
        assert NO_ORPHANS_LINE == "0 orphaned busy loops"
        assert reaped_line([4242]) == "reaped 1 orphaned busy loop (pid 4242)"
        assert reaped_line([1, 2]) == "reaped 2 orphaned busy loops (pids 1, 2)"

    def test_the_probe_script_reads_the_load_the_cpus_and_three_burners(self):
        script = render_load_probe()
        assert "/proc/loadavg" in script and "nproc" in script
        assert "sed -n '1,3p'" in script and "burner" in script


@unittest.skipUnless(shutil.which("ps"), "needs procps `ps`")
class RealPsRowTests(unittest.TestCase):
    def test_a_real_burner_parses_and_is_kept_because_its_parent_is_not_init(self):
        if os.getppid() == 1:
            self.skipTest(
                "this process is PID 1, so its child would be reparented to 1"
            )
        child = subprocess.Popen(["sh", "-c", "while :; do :; done"])
        try:
            listing = subprocess.run(
                ["ps", "-eww", "-o", "pid=,ppid=,user=,etimes=,args="],
                capture_output=True,
                text=True,
                check=True,
            ).stdout.splitlines()
            rows = [parse_process_row(line) for line in listing]
            mine = [row for row in rows if row is not None and row.pid == child.pid]
            assert len(mine) == 1, (child.pid, listing[:5])
            assert mine[0].args == LOOP, mine[0]
            assert mine[0].ppid == os.getpid(), mine[0]
            # Age and owner aside, the parent rule alone keeps it: the child is not reparented.
            assert child.pid not in orphan_busy_loop_pids(listing, min_age=0)
        finally:
            child.terminate()
            child.wait(timeout=10)


class KillReportTests(unittest.TestCase):
    def test_only_alive_rows_are_survivors_and_junk_is_ignored(self):
        assert survivors_of("alive 12\nalive x\nnoise\n  alive 40\n") == [12, 40]
        assert survivors_of("") == []


@unittest.skipUnless(
    shutil.which("ps") and shutil.which("bash"), "needs bash and procps `ps`"
)
class RealKillTests(unittest.TestCase):
    def test_the_rendered_kill_script_ends_a_real_burner_and_the_count_is_confirmed(
        self,
    ):
        # Detached and quoted as the leak is, so `ps` shows the exact args the matcher needs.
        child = subprocess.Popen(
            ["sh", "-c", "while :; do :; done"], start_new_session=True
        )
        try:
            listing = subprocess.run(
                ["ps", "-eww", "-o", "pid=,ppid=,user=,etimes=,args="],
                capture_output=True,
                text=True,
                check=True,
            ).stdout.splitlines()
            mine = [
                row
                for row in map(parse_process_row, listing)
                if row and row.pid == child.pid
            ]
            assert len(mine) == 1 and mine[0].args == LOOP, mine
            assert child.poll() is None, "the burner must be running before the kill"

            result = subprocess.run(
                ["bash", "-s"],
                input=render_busy_loop_kill([child.pid]),
                text=True,
                capture_output=True,
                check=False,
                timeout=60,
            )

            assert result.returncode == 0, result.stderr
            # Nothing is reported alive, so the count line counts the burner as reaped.
            assert survivors_of(result.stdout) == [], result.stdout
            assert reaped_line([child.pid]) == (
                f"reaped 1 orphaned busy loop (pid {child.pid})"
            )
            # The burner is dead: it died by TERM or KILL, not by exiting on its own.
            status = child.wait(timeout=10)
            assert status in (-signal.SIGTERM, -signal.SIGKILL), status
        finally:
            if child.poll() is None:
                child.kill()
                child.wait(timeout=10)


class HoldFlowTests(HarnessCase):
    def setUp(self) -> None:
        super().setUp()
        self.harness.write_state("droplet.json", _droplet_state())
        self.harness.materialize_identity()
        (self.harness.root / "README.md").write_text("hello\n", encoding="utf-8")

    def test_suite_reads_the_load_before_the_sync_and_scans_before_the_reap(self):
        result = self.harness.run("suite", "--", *SUITE_ARGS)

        assert result.code == 0, result.stderr
        calls = self.harness.ssh_calls()
        load = calls.index(_only(calls, "bash -s vm-load"))
        assert load < calls.index(_only(calls, "bash -s unit-sync"))
        scan = calls.index(_only(calls, "bash -s busy-loop-scan"))
        # The lab-daemon reap and the unit check run first: the orphan scan is the last thing.
        assert calls.index(_only(calls, "bash -s daemon-reap-end")) < scan
        assert not any("busy-loop-kill" in call for call in calls), calls
        assert NO_ORPHANS_LINE in result.stdout.splitlines(), result.stdout

    def test_run_synced_keeps_the_command_status_and_reaps_after_it(self):
        result = self.harness.run("run-synced", "--", "sh", "-c", "exit 7")

        assert result.code == 7, result.stderr
        calls = self.harness.ssh_calls()
        _only(calls, "bash -s vm-load")
        _only(calls, "bash -s busy-loop-scan")
        assert NO_ORPHANS_LINE in result.stdout.splitlines(), result.stdout
