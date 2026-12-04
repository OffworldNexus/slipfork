"""End-of-run and leaked-daemon reap, and the store reset scope: real processes and real bash."""

from __future__ import annotations

import os
import shlex
import signal
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

from do_vm.config import LIVE_RUNTIME_DIR, SUITE_RUNTIME_DIR, SUITE_TEST_ROOT
from do_vm.render_lab import (
    render_daemon_reap,
    render_store_reset,
    store_subvolume_scope_awk,
)

READY_GRACE_SECONDS = 10
# The default inner script writes the ready marker once it is exec'd, then waits on stdin.
DEFAULT_INNER = ': > "$SF_READY"; read _'


class DaemonReapScopeTests(unittest.TestCase):
    """The rendered reap names and stops only lab daemons under the lab scopes (real processes)."""

    def setUp(self) -> None:
        # Disk-backed scratch, not the RAM-backed default /tmp.
        self._tmp = tempfile.TemporaryDirectory(dir="/var/tmp")
        self.base = Path(self._tmp.name)
        self.runtime = self.base / "slipfork-runtime"
        self.test_root = self.base / "root"
        self.live_base = self.base / "live"
        self.procs: list[subprocess.Popen[bytes]] = []

    def tearDown(self) -> None:
        for proc in self.procs:
            if proc.poll() is None:
                proc.kill()
            proc.wait()
            if proc.stdin is not None:
                proc.stdin.close()
        self._tmp.cleanup()

    def spawn(
        self,
        argv0: str,
        runtime: str,
        *tokens: str,
        inner: str = DEFAULT_INNER,
        state: str | None = None,
    ) -> subprocess.Popen[bytes]:
        # `exec -a` gives the real process the argv0 under test. The call returns once the inner
        # script has written its ready marker, so the reap never races an un-exec'd process.
        ready = self.base / f"ready-{len(self.procs)}"
        env = {
            "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
            "XDG_RUNTIME_DIR": runtime,
            "SF_INNER": inner,
            "SF_READY": str(ready),
        }
        if state is not None:
            env["XDG_STATE_HOME"] = state
        proc = subprocess.Popen(
            ["bash", "-c", 'exec -a "$0" bash -c "$SF_INNER" "$@"', argv0, *tokens],
            stdin=subprocess.PIPE,
            env=env,
        )
        self.procs.append(proc)
        deadline = time.monotonic() + READY_GRACE_SECONDS
        while not ready.exists():
            assert proc.poll() is None, f"{argv0} exited before it was ready"
            assert time.monotonic() < deadline, f"{argv0} never became ready"
            time.sleep(0.02)
        return proc

    def wait_dead(self, proc: subprocess.Popen[bytes]) -> bool:
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            if proc.poll() is not None:
                return True
            time.sleep(0.05)
        return False

    def reap(self, *, end_of_run: bool = False) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            ["sh", "-s"],
            input=render_daemon_reap(
                runtime=str(self.runtime),
                test_root=str(self.test_root),
                live_runtime=str(self.live_base),
                end_of_run=end_of_run,
            ),
            text=True,
            capture_output=True,
            check=False,
        )

    def test_reap_kills_only_lab_daemons_under_the_suite_runtime(self):
        runtime = str(self.runtime)
        lab_daemon = self.spawn("__daemon", runtime)
        lab_supervisor = self.spawn("__supervise", f"{runtime}/3")
        lab_world = self.spawn("/opt/x/slipfork-world-init", f"{runtime}/4")
        sibling = self.spawn("__daemon", f"{runtime}-old")
        # A registry-live lab daemon leaked under the test root, outside the suite runtime.
        lab_registry = self.spawn("__daemon", f"{self.test_root}/registry-live-7")
        # A SIGTERM-ignoring lab daemon: the reap must escalate to SIGKILL after its grace.
        stubborn = self.spawn(
            "__daemon", f"{runtime}/5", inner='trap "" TERM; : > "$SF_READY"; read _'
        )
        # The Makefile `live-test` base: a `colour` slot leaked by an earlier run is in scope too.
        lab_live = self.spawn("__daemon", f"{self.live_base}/14/colour-1")
        live_sibling = self.spawn("__daemon", f"{self.base}/live-old/14")
        root_sibling = self.spawn("__daemon", f"{self.base}/root-old/x")
        system_unit = self.spawn("/usr/bin/slipfork", runtime, "__daemon")
        installed_unit = self.spawn("/usr/local/bin/slipfork", runtime, "__daemon")
        unrelated = self.spawn("sleep-like", runtime)

        result = self.reap()
        assert result.returncode == 0, result.stderr
        assert "reaped 6 lab daemon(s) left by an earlier run" in result.stdout
        assert (
            f"slipfork: reaped lab daemon pid {lab_daemon.pid} "
            "(runtime (base), state -)"
        ) in result.stdout

        for proc in (lab_daemon, lab_supervisor, lab_world, lab_registry, lab_live):
            assert self.wait_dead(proc), "a lab-scoped process survived the reap"
            assert proc.returncode == -signal.SIGTERM, (
                "a lab daemon must die of SIGTERM"
            )
        assert self.wait_dead(stubborn), (
            "a SIGTERM-ignoring lab daemon survived the reap"
        )
        assert stubborn.returncode == -signal.SIGKILL, "the survivor must be SIGKILLed"
        for proc in (
            sibling,
            root_sibling,
            live_sibling,
            system_unit,
            installed_unit,
            unrelated,
        ):
            assert proc.poll() is None, (
                "the reap touched a process outside the lab scope"
            )

    def test_start_of_run_reap_names_each_owner_and_the_count(self):
        leaked = self.spawn("__daemon", f"{self.runtime}/last-3679923-heads")
        leaked_state = self.spawn(
            "__supervise",
            f"{self.test_root}/registry-live-7/runtime",
            state=f"{self.test_root}/registry-live-7/state",
        )

        result = self.reap()
        assert result.returncode == 0, result.stderr
        assert result.stderr == ""
        assert (
            f"slipfork: reaped lab daemon pid {leaked.pid} "
            "(runtime last-3679923-heads, state -)"
        ) in result.stdout
        assert (
            f"slipfork: reaped lab daemon pid {leaked_state.pid} "
            "(runtime registry-live-7/runtime, state registry-live-7/state)"
        ) in result.stdout
        assert (
            "slipfork: reaped 2 lab daemon(s) left by an earlier run: " in result.stdout
        )
        assert self.wait_dead(leaked) and self.wait_dead(leaked_state)

    def test_end_of_run_leak_fails_the_run_and_names_each_owner(self):
        leaked = self.spawn("__daemon", f"{self.runtime}/last-3679923-heads")
        leaked_state = self.spawn(
            "__supervise",
            f"{self.test_root}/registry-live-7/runtime",
            state=f"{self.test_root}/registry-live-7/state",
        )
        user_unit = self.spawn("__daemon", f"/run/user/{os.getuid()}")

        result = self.reap(end_of_run=True)
        assert result.returncode == 1, result.stdout + result.stderr
        assert result.stdout == ""
        assert (
            f"slipfork: reaped lab daemon pid {leaked.pid} "
            "(runtime last-3679923-heads, state -)"
        ) in result.stderr
        assert (
            "slipfork: 2 lab daemon(s) leaked by this run's suites: "
            "runtime last-3679923-heads, state -; "
            "runtime registry-live-7/runtime, state registry-live-7/state; "
            "next: fix the owning suite's teardown"
        ) in result.stderr
        assert self.wait_dead(leaked) and self.wait_dead(leaked_state)
        assert user_unit.poll() is None, "the end-of-run reap touched the user unit"

    def test_end_of_run_sigkills_a_term_ignoring_leak_and_still_fails(self):
        stubborn = self.spawn(
            "__daemon",
            f"{self.runtime}/5",
            inner='trap "" TERM; : > "$SF_READY"; read _',
        )

        result = self.reap(end_of_run=True)
        assert result.returncode == 1, result.stderr
        assert "(runtime 5, state -)" in result.stderr
        assert self.wait_dead(stubborn)
        assert stubborn.returncode == -signal.SIGKILL, (
            "the TERM-ignorer must be SIGKILLed"
        )

    def test_end_of_run_with_no_leak_exits_zero_and_keeps_the_user_unit(self):
        user_unit = self.spawn("__daemon", f"/run/user/{os.getuid()}")
        sibling = self.spawn("__daemon", f"{self.runtime}-old")

        result = self.reap(end_of_run=True)
        assert result.returncode == 0, result.stderr
        assert (result.stdout, result.stderr) == ("", "")
        assert user_unit.poll() is None, "the end-of-run reap touched the user unit"
        assert sibling.poll() is None, "the end-of-run reap touched a sibling runtime"

    def test_survivor_message_is_one_line_with_the_ssh_next_step(self):
        script = render_daemon_reap(end_of_run=True)
        survivor_line = next(
            line for line in script.splitlines() if "survived SIGKILL" in line
        )
        assert survivor_line.count("next:") == 1
        assert (
            "next: tools/do_vm.py ssh -- ps -fp $pids, inspect, then re-run tools/do_vm.py test"
            in survivor_line
        )
        assert script.index("kill -9") < script.index("survived SIGKILL")

    def test_default_reap_targets_the_suite_runtime_and_never_the_system_unit(self):
        script = render_daemon_reap()
        assert f"runtime={SUITE_RUNTIME_DIR}\n" in script
        assert f"test_root={SUITE_TEST_ROOT}\n" in script
        assert f"live_runtime={LIVE_RUNTIME_DIR}\n" in script
        assert "/usr/bin/slipfork" in script
        assert "/usr/local/bin/slipfork" in script
        assert "continue\n" in script
        # Every kill sits behind the scope and argv gates, never a bare pid scan.
        assert script.index("kill -9") > script.index(
            "XDG_RUNTIME_DIR=($runtime|$test_root|$live_runtime)"
        )
        assert script.index("kill -9") > script.index("/usr/bin/slipfork")

    def test_reap_fails_closed_on_the_system_user_unit_runtime(self):
        # The per-user unit runs under /run/user/<uid>, which is in neither scope.
        script = render_daemon_reap()
        assert "/run/user" not in script
        assert script.index("kill -9") > script.index(
            "XDG_RUNTIME_DIR=($runtime|$test_root|$live_runtime)"
        )


class StoreResetScopeTests(unittest.TestCase):
    """The store reset deletes only subvolumes strictly inside the store (pure, no disk)."""

    LISTING = (
        "ID 256 gen 9 top level 5 path .slipfork-store\n"
        "ID 257 gen 9 top level 5 path .slipfork-store/img/a\n"
        "ID 258 gen 9 top level 5 path .slipfork-store/img/a/step 1\n"
        "ID 259 gen 9 top level 5 path .slipfork-store-old/x\n"
        "ID 260 gen 9 top level 5 path home/snap path .slipfork-store/b\n"
        "ID 261 gen 9 top level 5 path .slipfork-store/../escape\n"
        "ID 262 gen 9 top level 5 path .slipfork-store/a/../../victim\n"
        "ID 263 gen 9 top level 5 path other/vol\n"
    )

    def test_scope_keeps_only_strict_store_children(self):
        prog = store_subvolume_scope_awk()
        out = subprocess.run(
            ["awk", "-v", "rel=.slipfork-store", prog],
            input=self.LISTING,
            capture_output=True,
            text=True,
            check=True,
        ).stdout.splitlines()
        assert out == [".slipfork-store/img/a", ".slipfork-store/img/a/step 1"]

    FIND_PREDICATE_ALLOWLIST = frozenset(
        {"-print", "-quit", "-inum", "-type", "-maxdepth"}
    )

    def setUp(self) -> None:
        # Disk-backed, not the RAM-backed default /tmp.
        self._tmp = tempfile.TemporaryDirectory(dir="/var/tmp")
        self.tmp_path = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def _rendered_store_finds(self) -> list[str]:
        """Return each `find "$store" ...` statement from the rendered reset, verbatim."""
        return [
            line.strip()
            for line in render_store_reset().splitlines()
            if 'find "$store"' in line
        ]

    def test_store_reset_find_uses_only_allowlisted_predicates(self):
        finds = self._rendered_store_finds()
        assert finds, "store reset must check for surviving subvolumes with find"
        for line in finds:
            args = shlex.split(line.split('find "$store"', 1)[1].rstrip(")"))
            predicates = [arg for arg in args if arg.startswith("-")]
            unknown = set(predicates) - self.FIND_PREDICATE_ALLOWLIST
            assert not unknown, (
                f"non-GNU/unlisted find predicate(s) {unknown} in: {line}"
            )

    def test_store_reset_find_runs_under_gnu_find_on_a_real_directory(self):
        # Run the exact rendered statement against a disk directory: an invalid predicate
        # (such as `-inode`) makes `find` exit non-zero, and `set -e` turns that into a failure.
        with tempfile.TemporaryDirectory(dir=self.tmp_path) as tmp:
            store = Path(tmp) / "store"
            (store / "img").mkdir(parents=True)
            (store / "img" / "layer.tar").write_text("x", encoding="utf-8")
            for line in self._rendered_store_finds():
                result = subprocess.run(
                    [
                        "bash",
                        "-c",
                        'set -eu\nstore="$1"\n' + line + '\nprintf "%s" "$_nested"',
                        "bash",
                        str(store),
                    ],
                    capture_output=True,
                    text=True,
                    check=False,
                )
                assert result.returncode == 0, result.stderr
                assert result.stdout == "", (
                    "plain files must not look like subvolume roots"
                )

    def test_scope_ignores_empty_listing(self):
        prog = store_subvolume_scope_awk()
        out = subprocess.run(
            ["awk", "-v", "rel=.slipfork-store", prog],
            input="\n",
            capture_output=True,
            text=True,
            check=True,
        ).stdout
        assert out == ""


if __name__ == "__main__":
    unittest.main()
