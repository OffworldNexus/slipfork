"""`keep_log.py`: the pid-limit reader and the logged run, on a real temp tree and real processes."""

from __future__ import annotations

import importlib.util
import io
import os
import shutil
import sys
import tempfile
import unittest
from pathlib import Path
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from types import ModuleType

TOOLS_DIR = Path(__file__).resolve().parent.parent


def _load_tool(name: str) -> ModuleType:
    path = TOOLS_DIR / f"{name}.py"
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    sys.modules[name] = mod
    spec.loader.exec_module(mod)
    return mod


keep_log = _load_tool("keep_log")
PidFacts = keep_log.PidFacts
LoggedRun = keep_log.LoggedRun
coverage_mod = _load_tool("coverage_report")

# A per-command systemd scope, as agents run commands here: it carries no pids.max file.
SCOPE = "user.slice/user-1000.slice/user@1000.service/opencode.slice/run-p1-i1.scope"


def _write_cgroup(root: Path, path: str, files: dict[str, str]) -> None:
    directory = root.joinpath(*path.split("/"))
    directory.mkdir(parents=True, exist_ok=True)
    for name, text in files.items():
        (directory / name).write_text(text, encoding="utf-8")


class _Scratch(unittest.TestCase):
    def setUp(self) -> None:
        scratch = "/var/tmp" if os.path.isdir("/var/tmp") else None
        self.root = Path(tempfile.mkdtemp(prefix="keep-log-test-", dir=scratch))
        self.addCleanup(shutil.rmtree, self.root, ignore_errors=True)


class PidFactsTests(_Scratch):
    def setUp(self) -> None:
        super().setUp()
        self.cgroups = self.root / "cgroup"
        self.proc = self.root / "self-cgroup"

    def _host(
        self,
        *,
        user_max: str = "1351",
        user_events: str = "max 37",
        opencode_max: str = "2048",
        proc_text: str | None = None,
    ) -> PidFacts:
        _write_cgroup(
            self.cgroups,
            "user.slice",
            {"pids.max": "max\n", "pids.current": "300\n"},
        )
        _write_cgroup(
            self.cgroups,
            "user.slice/user-1000.slice",
            {
                "pids.max": f"{user_max}\n",
                "pids.current": "812\n",
                "pids.events": f"{user_events}\n",
            },
        )
        _write_cgroup(
            self.cgroups,
            "user.slice/user-1000.slice/user@1000.service",
            {"pids.max": "max\n", "pids.current": "243\n"},
        )
        _write_cgroup(
            self.cgroups,
            "user.slice/user-1000.slice/user@1000.service/opencode.slice",
            {
                "pids.max": f"{opencode_max}\n",
                "pids.current": "83\n",
                "pids.events": "max 0\n",
            },
        )
        _write_cgroup(self.cgroups, SCOPE, {})
        self.proc.write_text(
            proc_text if proc_text is not None else f"0::/{SCOPE}\n", encoding="utf-8"
        )
        return PidFacts(cgroup_root=self.cgroups, proc_cgroup=self.proc)

    def test_the_tightest_finite_ancestor_binds_and_its_hit_is_flagged(self):
        self.assertEqual(
            self._host().line(),
            "pids: user-1000.slice pids.current=812/1351 pids.events max=37 "
            "(tightest pid cap above this run) <-- limit was hit",
        )

    def test_an_ancestor_that_never_hit_its_limit_is_not_flagged(self):
        self.assertEqual(
            self._host(user_events="max 0").line(),
            "pids: user-1000.slice pids.current=812/1351 pids.events max=0 "
            "(tightest pid cap above this run)",
        )

    def test_a_vanished_scope_walks_up_to_the_live_slice(self):
        gone = f"0::/{SCOPE.replace('run-p1-i1', 'run-gone')}\n"
        self.assertEqual(
            self._host(user_max="max", proc_text=gone).line(),
            "pids: opencode.slice pids.current=83/2048 pids.events max=0 "
            "(tightest pid cap above this run)",
        )

    def test_no_finite_limit_prints_nothing(self):
        self.assertIsNone(self._host(user_max="max", opencode_max="max").line())

    def test_cgroup_v1_prints_nothing(self):
        self.assertIsNone(
            self._host(proc_text="12:pids:/user.slice/user-1000.slice\n").line()
        )

    def test_an_unreadable_proc_file_prints_nothing(self):
        self.assertIsNone(
            PidFacts(cgroup_root=self.root, proc_cgroup=self.root / "absent").line()
        )

    def test_this_host_names_a_finite_limit_or_stays_silent(self):
        line = PidFacts().line()
        self.assertTrue(line is None or line.startswith("pids: "), line)


class LoggedRunTests(_Scratch):
    def setUp(self) -> None:
        super().setUp()
        self.log = self.root / "logs" / "run.log"
        self.console = io.StringIO()
        self.err = io.StringIO()
        # A temp tree with no pid limit: the footer carries no `pids:` line.
        self.pids = PidFacts(cgroup_root=self.root, proc_cgroup=self.root / "absent")

    def _run(self, code: str, *, retry: bool = True) -> int:
        runner = LoggedRun(
            self.log, retry=retry, pids=self.pids, console=self.console, err=self.err
        )
        return runner.run([sys.executable, "-c", code])

    def _attempts(self) -> int:
        return self.log.read_text(encoding="utf-8").count("==== attempt ")

    def test_a_passing_run_is_quiet_and_still_fully_logged(self):
        self.assertEqual(self._run("print('alpha'); print('beta')"), 0)
        self.assertEqual(self.console.getvalue(), "alpha\nbeta\n")
        self.assertEqual(self.err.getvalue(), "")
        self.assertIn("alpha\nbeta\n", self.log.read_text(encoding="utf-8"))
        self.assertEqual(self._attempts(), 1)

    def test_a_test_failure_keeps_the_log_and_prints_its_cause_without_retrying(self):
        code = self._run(
            "import sys\n"
            "print('error: test failed, to rerun pass --test demo')\n"
            "print('Caused by:')\n"
            "print('  assertion left == right did not hold')\n"
            "sys.exit(3)\n"
        )
        self.assertEqual(code, 3)
        self.assertEqual(self._attempts(), 1)
        footer = self.err.getvalue()
        self.assertIn(f"keep_log: FAILED (exit 3); full log: {self.log}", footer)
        self.assertIn("keep_log: assertion left == right did not hold", footer)
        self.assertNotIn("host-resource", footer)

    def test_a_panic_is_never_retried_and_the_log_keeps_every_line(self):
        code = self._run(
            "import sys\n"
            "for index in range(40):\n"
            "    print(f'line {index}')\n"
            "print(\"thread 'roundtrip' panicked at src/lib.rs:7:5\")\n"
            "print('assertion `left == right` failed')\n"
            "sys.exit(101)\n"
        )
        self.assertEqual(code, 101)
        self.assertEqual(self._attempts(), 1)
        expected = "".join(f"line {index}\n" for index in range(40))
        expected += (
            "thread 'roundtrip' panicked at src/lib.rs:7:5\n"
            "assertion `left == right` failed\n"
        )
        self.assertIn(expected, self.log.read_text(encoding="utf-8"))
        self.assertIn(expected, self.console.getvalue())

    def test_a_panic_quoting_os_error_11_is_a_test_failure_not_a_host_failure(self):
        code = self._run(
            "import sys\n"
            "print(\"thread 'x' panicked at src/lib.rs:9:5: os error 11\")\n"
            "sys.exit(101)\n"
        )
        self.assertEqual(code, 101)
        self.assertEqual(self._attempts(), 1)
        footer = self.err.getvalue()
        self.assertIn(f"keep_log: FAILED (exit 101); full log: {self.log}", footer)
        self.assertNotIn("host-resource", footer)

    def test_a_host_resource_failure_is_retried_once_and_a_pass_is_a_pass(self):
        marker = self.root / "first-attempt.marker"
        code = self._run(
            "import pathlib, sys\n"
            f"marker = pathlib.Path({str(marker)!r})\n"
            "if not marker.exists():\n"
            "    marker.touch()\n"
            "    print('error: test failed, to rerun pass --test route_table_journey')\n"
            "    print('Caused by: could not execute process route_table_journey (never executed)')\n"
            "    print('Caused by: Resource temporarily unavailable (os error 11)')\n"
            "    sys.exit(101)\n"
            "print('test result: ok. 3 passed')\n"
        )
        self.assertEqual(code, 0)
        self.assertEqual(self._attempts(), 2)
        self.assertIn("test result: ok. 3 passed", self.console.getvalue())
        self.assertIn(
            "keep_log: host-resource failure (EAGAIN/pids), not a test failure; "
            "retrying once",
            self.err.getvalue(),
        )
        self.assertIn("(never executed)", self.log.read_text(encoding="utf-8"))

    def test_a_host_that_fails_twice_the_same_way_is_a_host_failure_not_a_flake(self):
        code = self._run(
            "import sys\n"
            "print('Caused by: could not execute process demo (never executed)')\n"
            "print('Caused by: Resource temporarily unavailable (os error 11)')\n"
            "sys.exit(101)\n"
        )
        self.assertEqual(code, 101)
        self.assertEqual(self._attempts(), 2)
        footer = self.err.getvalue()
        self.assertIn(
            "host-resource failure (EAGAIN/pids) after 2 attempts: not a test failure, "
            "not a flake",
            footer,
        )
        self.assertNotIn("keep_log: FAILED", footer)
        self.assertIn(
            "Caused by: could not execute process demo (never executed)", footer
        )

    def test_no_retry_reports_the_host_failure_after_one_attempt(self):
        code = self._run(
            "import sys\nprint('failed to spawn work thread')\nsys.exit(101)\n",
            retry=False,
        )
        self.assertEqual(code, 101)
        self.assertEqual(self._attempts(), 1)
        self.assertIn(
            "host-resource failure (EAGAIN/pids) after 1 attempt:", self.err.getvalue()
        )

    def test_the_failure_footer_names_the_tightest_pid_cap(self):
        _write_cgroup(
            self.root / "cg",
            "user.slice/user-1000.slice",
            {"pids.max": "10\n", "pids.current": "9\n", "pids.events": "max 2\n"},
        )
        proc = self.root / "self-cgroup"
        proc.write_text("0::/user.slice/user-1000.slice/run.scope\n", encoding="utf-8")
        runner = LoggedRun(
            self.log,
            retry=False,
            pids=PidFacts(cgroup_root=self.root / "cg", proc_cgroup=proc),
            console=self.console,
            err=self.err,
        )
        self.assertEqual(
            runner.run([sys.executable, "-c", "import sys; sys.exit(2)"]), 2
        )
        self.assertIn(
            "pids: user-1000.slice pids.current=9/10 pids.events max=2 "
            "(tightest pid cap above this run) <-- limit was hit",
            self.err.getvalue(),
        )


class CoverageSpawnTests(_Scratch):
    def test_the_coverage_child_log_keeps_both_streams_under_one_header(self):
        log = self.root / "coverage.log"
        code, stdout, _ = coverage_mod._spawn(
            [
                sys.executable,
                "-c",
                "import sys; print('to-out'); print('to-err', file=sys.stderr); sys.exit(4)",
            ],
            dict(os.environ),
            echo_stdout=False,
            log=log,
        )
        self.assertEqual(code, 4)
        self.assertEqual(stdout, "to-out\n")
        text = log.read_text(encoding="utf-8")
        self.assertTrue(text.startswith("==== "), text)
        self.assertEqual(text.count("==== "), 1)
        self.assertIn("to-out", text.splitlines())
        self.assertIn("to-err", text.splitlines())


class MainTests(_Scratch):
    def test_run_takes_a_log_and_the_command_after_double_dash(self):
        log = self.root / "cli.log"
        code = keep_log.main(
            ["run", "--log", str(log), "--", sys.executable, "-c", "pass"]
        )
        self.assertEqual(code, 0)
        self.assertIn("==== attempt 1:", log.read_text(encoding="utf-8"))

    def test_the_default_log_dir_is_keep_log_dir_then_var_tmp(self):
        self.assertEqual(
            keep_log.default_log_dir({"KEEP_LOG_DIR": "/srv/logs"}), Path("/srv/logs")
        )
        self.assertEqual(keep_log.default_log_dir({}), Path("/var/tmp"))


if __name__ == "__main__":
    unittest.main()
