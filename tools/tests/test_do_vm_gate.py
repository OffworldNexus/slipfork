"""The lab VM gate: self-taken, bounded, live waits, re-entrancy, and `run-synced`.

Every journey runs real processes against a real lock file on disk: holder and waiter children that
go through the composition root (`gate_from_environment`), a bare `flock` wrapper, and the fake
`doctl`/`ssh` scripts. Nothing fakes the lock; the one spy only records real `VmGate.acquire` calls
and then delegates to them.
"""

from __future__ import annotations

import io
import os
import shutil
import subprocess
import sys
import time
import unittest
from pathlib import Path

from do_vm_support import HarnessCase, TOOLS_DIR, _droplet_state
from do_vm.cli import gate_from_environment
from do_vm.gate import VmGate

PYTHON = sys.executable

# Takes the gate through the composition root, says `held`, and keeps it until its stdin closes.
_HOLDER = """
import sys
sys.path.insert(0, sys.argv[1])
from do_vm.cli import gate_from_environment

gate = gate_from_environment(command="do_vm.py holder", stream=sys.stderr)
with gate.hold():
    print("held", flush=True)
    sys.stdin.readline()
"""

# Takes the gate once and prints `in`; a refused gate exits 2 with one `error:` line, as `main` does.
_WAITER = """
import sys
sys.path.insert(0, sys.argv[1])
from do_vm.config import HarnessError
from do_vm.cli import gate_from_environment

gate = gate_from_environment(command="do_vm.py waiter", stream=sys.stderr)
try:
    with gate.hold():
        print("in", flush=True)
except HarnessError as error:
    print(f"error: {error}", file=sys.stderr, flush=True)
    sys.exit(2)
"""


def _await_text(path: Path, needle: str, seconds: float = 20.0) -> str:
    """Poll a file the child writes until `needle` appears; bounded, never a blind sleep."""
    deadline = time.monotonic() + seconds
    while True:
        text = (
            path.read_text(encoding="utf-8", errors="replace") if path.exists() else ""
        )
        if needle in text:
            return text
        if time.monotonic() >= deadline:
            raise AssertionError(f"{needle!r} never appeared in {path}; saw {text!r}")
        time.sleep(0.05)


class GateJourneyTests(HarnessCase):
    def setUp(self) -> None:
        super().setUp()
        self.children: list[subprocess.Popen] = []
        self.addCleanup(self._reap_children)

    def _reap_children(self) -> None:
        for child in self.children:
            if child.poll() is None:
                child.kill()
                child.wait(timeout=10)

    def _env(self, timeout: str) -> dict[str, str]:
        return {
            **os.environ,
            "SLIPFORK_VM_GATE_LOCK": str(self.gate_lock),
            "SLIPFORK_VM_GATE_TIMEOUT": timeout,
            "SLIPFORK_VM_GATE_HELD": "",
        }

    def spawn(
        self,
        code: str,
        name: str,
        timeout: str,
        *,
        stdin: int | None = None,
        pass_fds: tuple[int, ...] = (),
    ) -> tuple[subprocess.Popen, Path, Path]:
        out, err = self.tmp_path / f"{name}.out", self.tmp_path / f"{name}.err"
        with out.open("w") as stdout, err.open("w") as stderr:
            child = subprocess.Popen(
                [PYTHON, "-c", code, str(TOOLS_DIR)],
                env=self._env(timeout),
                stdin=stdin,
                stdout=stdout,
                stderr=stderr,
                pass_fds=pass_fds,
                text=True,
            )
        self.children.append(child)
        return child, out, err

    def run_waiter(
        self, timeout: str, *, pass_fds: tuple[int, ...] = ()
    ) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [PYTHON, "-c", _WAITER, str(TOOLS_DIR)],
            env=self._env(timeout),
            capture_output=True,
            text=True,
            timeout=60,
            pass_fds=pass_fds,
            check=False,
        )

    def hold_gate(self) -> subprocess.Popen:
        """A child that takes the harness gate, and keeps it until its stdin is closed."""
        child, out, _ = self.spawn(_HOLDER, "holder", "60", stdin=subprocess.PIPE)
        _await_text(out, "held")
        return child

    def release(self, holder: subprocess.Popen) -> None:
        assert holder.stdin is not None
        holder.stdin.close()
        assert holder.wait(timeout=20) == 0

    def test_waiter_names_the_holder_live_and_proceeds_after_release(self):
        holder = self.hold_gate()
        waiter, out, err = self.spawn(_WAITER, "waiter", "30")
        text = _await_text(err, "waiting for the lab VM gate: held by")
        assert f"held by {holder.pid} do_vm.py holder" in text
        self.release(holder)
        assert waiter.wait(timeout=20) == 0
        assert out.read_text(encoding="utf-8").strip() == "in"
        assert "acquired the lab VM gate" in err.read_text(encoding="utf-8")

    def test_deadline_refuses_with_one_error_line_and_a_next_line(self):
        holder = self.hold_gate()
        done = self.run_waiter("1")
        assert done.returncode == 2, done.stderr
        lines = done.stderr.splitlines()
        assert sum(line.startswith("error:") for line in lines) == 1, lines
        assert any(line.startswith("next: wait for that run") for line in lines), lines
        assert f"still held by {holder.pid} do_vm.py holder" in done.stderr
        self.release(holder)

    def test_open_but_unlocked_descriptor_under_a_real_holder_is_not_inherited(self):
        holder = self.hold_gate()
        fd = os.open(self.gate_lock, os.O_RDWR)
        self.addCleanup(os.close, fd)
        done = self.run_waiter("1", pass_fds=(fd,))
        assert done.returncode == 2, done.stderr
        assert f"still held by {holder.pid} do_vm.py holder" in done.stderr
        assert "inherited" not in done.stderr
        self.release(holder)

    def test_open_but_unlocked_descriptor_with_no_holder_acquires_normally(self):
        fd = os.open(self.gate_lock, os.O_RDWR | os.O_CREAT, 0o644)
        self.addCleanup(os.close, fd)
        done = self.run_waiter("5", pass_fds=(fd,))
        assert done.returncode == 0, done.stderr
        assert done.stdout.strip() == "in"
        assert "inherited" not in done.stderr
        assert "waiting for" not in done.stderr

    def test_bare_flock_wrapper_is_detected_through_the_inherited_descriptor(self):
        flock = shutil.which("flock")
        if flock is None:
            self.skipTest("util-linux flock is not installed")
        done = subprocess.run(
            [flock, str(self.gate_lock), PYTHON, "-c", _WAITER, str(TOOLS_DIR)],
            env=self._env("5"),
            capture_output=True,
            text=True,
            timeout=60,
            check=False,
        )
        assert done.returncode == 0, done.stderr
        assert done.stdout.strip() == "in"
        assert "already held by an inherited flock on fd" in done.stderr
        assert "waiting for" not in done.stderr

    def test_env_var_opt_in_takes_no_lock_and_says_so(self):
        holder = self.hold_gate()
        self.monkeypatch.setenv("SLIPFORK_VM_GATE_HELD", "1")
        self.monkeypatch.setenv("SLIPFORK_VM_GATE_TIMEOUT", "0")
        stream = io.StringIO()
        # A zero deadline would refuse at once if this tried to lock: it must not.
        with gate_from_environment(command="do_vm.py reentrant", stream=stream).hold():
            pass
        assert (
            "lab VM gate already held by the caller (SLIPFORK_VM_GATE_HELD=1)"
            in stream.getvalue()
        )
        self.release(holder)

    def test_status_up_and_down_do_not_take_the_gate(self):
        holder = self.hold_gate()
        harness = self.harness
        harness.materialize_identity()
        for args in (("status",), ("up", "--yes"), ("down", "--yes")):
            result = harness.run(*args)
            assert result.code == 0, (args, result.stderr)
            assert "still held" not in result.stderr
        self.release(holder)

    def test_sync_waits_then_refuses_at_the_deadline_naming_the_holder(self):
        holder = self.hold_gate()
        harness = self.harness
        result = harness.run("sync", env={"SLIPFORK_VM_GATE_TIMEOUT": "0"})
        assert result.code == 2
        assert f"still held by {holder.pid} do_vm.py holder" in result.stderr
        assert "next: wait for that run to finish" in result.stderr
        assert harness.ssh_calls() == []
        self.release(holder)

    def test_run_synced_waits_then_refuses_naming_the_holder_and_never_syncs(self):
        holder = self.hold_gate()
        harness = self.harness
        result = harness.run(
            "run-synced", "--", "true", env={"SLIPFORK_VM_GATE_TIMEOUT": "0"}
        )
        assert result.code == 2
        assert f"still held by {holder.pid} do_vm.py holder" in result.stderr
        assert harness.ssh_calls() == []
        self.release(holder)

    def test_run_synced_without_a_command_refuses_before_any_gate_wait(self):
        holder = self.hold_gate()
        result = self.harness.run("run-synced", env={"SLIPFORK_VM_GATE_TIMEOUT": "0"})
        assert result.code == 2
        assert "needs a command" in result.stderr
        assert "still held" not in result.stderr
        assert "waiting for" not in result.stderr
        self.release(holder)

    def test_invalid_wait_seconds_refuse_with_a_next_line(self):
        for raw in ("abc", "-1"):
            result = self.harness.run("sync", env={"SLIPFORK_VM_GATE_TIMEOUT": raw})
            assert result.code == 2, raw
            assert (
                "SLIPFORK_VM_GATE_TIMEOUT must be a whole number of seconds"
                in result.stderr
            )
            assert any(
                line.startswith("next:") for line in result.stderr.splitlines()
            ), raw
            assert self.harness.ssh_calls() == []


class RunSyncedGateTests(HarnessCase):
    def test_run_synced_holds_the_gate_once_syncs_once_then_runs_the_command(self):
        harness = self.harness
        harness.write_state("droplet.json", _droplet_state())
        harness.materialize_identity()
        (harness.root / "README.md").write_text("hello\n", encoding="utf-8")
        acquisitions: list[str] = []
        real_acquire = VmGate.acquire

        def counted_acquire(gate: VmGate) -> None:
            real_acquire(gate)
            # The holder record written under the gate: the subcommand name only, no argv.
            acquisitions.append((self.gate_lock.read_text(encoding="utf-8")))

        self.monkeypatch.setattr(VmGate, "acquire", counted_acquire)
        result = harness.run("run-synced", "--", "sh", "-c", "exit 7")
        assert result.code == 7, result.stderr
        assert len(acquisitions) == 1, "run-synced must take the gate exactly once"
        assert acquisitions[0].strip().split(" ", 2)[2] == "do_vm.py run-synced"
        assert "synced 1 file(s)" in result.stdout
        calls = harness.ssh_calls()
        tar = [index for index, call in enumerate(calls) if "tar -x -C" in call]
        command = [
            index for index, call in enumerate(calls) if "sh -c 'exit 7'" in call
        ]
        assert len(tar) == 1, calls
        assert len(command) == 1, calls
        assert tar[0] < command[0], "the sync must come before the command"
        assert sum("bash -s product-install" in call for call in calls) == 1


if __name__ == "__main__":
    unittest.main()
