"""`do_vm.py suite`: parsing, refusals, the shared envelope, one run flow, and the output lines."""

from __future__ import annotations

import unittest
from pathlib import Path

from do_vm_support import HarnessCase, REPO_ROOT, _droplet_state, _only
from do_vm.cli import build_parser
from do_vm.config import (
    REMOTE_TREE,
    SUITE_HOME,
    SUITE_RUNTIME_DIR,
    SUITE_TEST_ROOT,
    HarnessError,
)
from do_vm.ssh import forwarded_command, suite_command
from do_vm.suite import cargo_command, live_suite_args, read_live_suites
from do_vm.suite_run import (
    MAX_REPEAT,
    checked_suite_args,
    phase_line,
    summary_line,
)

HOME = Path("/home/tester")
SUITE_ARGS = live_suite_args("slipfork", "critical_status_live")


class SuiteArgumentTests(unittest.TestCase):
    def test_repeat_identity_and_cargo_arguments_parse(self):
        args = build_parser(HOME).parse_args(
            [
                "suite",
                "--repeat",
                "3",
                "--identity",
                "/keys/lab",
                "--",
                "-p",
                "slipfork",
                "--",
                "--test-threads=1",
            ]
        )
        assert args.command == "suite"
        assert args.repeat == 3
        assert args.identity == ["/keys/lab"]
        assert args.gated is True
        assert forwarded_command(args.remote) == [
            "-p",
            "slipfork",
            "--",
            "--test-threads=1",
        ]

    def test_repeat_defaults_to_one_and_identity_to_none(self):
        args = build_parser(HOME).parse_args(["suite", "--", "-p", "slipfork"])
        assert args.repeat == 1
        assert args.identity == []
        assert forwarded_command(args.remote) == ["-p", "slipfork"]


class SuiteRefusalTests(unittest.TestCase):
    def assert_refused(self, remote: list[str], repeat: int, needle: str) -> None:
        with self.assertRaises(HarnessError) as raised:
            checked_suite_args(remote, repeat)
        message = str(raised.exception)
        assert needle in message, message
        assert message.count("\n") == 1 and "\nnext: " in message, message

    def test_no_cargo_arguments_is_refused_with_a_next_line(self):
        for remote in ([], ["--"]):
            with self.subTest(remote=remote):
                self.assert_refused(
                    remote, 1, "suite needs cargo test arguments after `--`"
                )

    def test_repeat_below_one_is_refused(self):
        self.assert_refused(
            ["--", "-p", "slipfork"], 0, "--repeat must be at least 1, got 0"
        )

    def test_repeat_above_the_cap_is_refused_with_the_reason(self):
        self.assert_refused(
            ["--", "-p", "slipfork"],
            MAX_REPEAT + 1,
            f"--repeat {MAX_REPEAT + 1} is above the cap of {MAX_REPEAT}: "
            "the VM gate is shared across leads",
        )

    def test_one_and_the_cap_are_accepted(self):
        for repeat in (1, MAX_REPEAT):
            with self.subTest(repeat=repeat):
                assert checked_suite_args(["--", "-p", "slipfork"], repeat) == [
                    "-p",
                    "slipfork",
                ]


class SuiteRefusesBeforeTheGateTests(HarnessCase):
    def test_refusals_exit_two_before_the_gate_and_before_any_ssh(self):
        refused = (
            ["suite"],
            ["suite", "--repeat", "0", "--", "-p", "slipfork"],
        )
        for argv in refused:
            with self.subTest(argv=argv):
                result = self.harness.run(*argv)
                assert result.code == 2, result.stderr
                assert result.stderr.startswith("error: "), result.stderr
                assert "next:" in result.stderr, result.stderr
        assert not self.gate_lock.exists(), (
            "a refused suite must never take the VM gate"
        )
        assert self.harness.ssh_calls() == []


class SuiteRunTests(HarnessCase):
    def test_repeat_runs_every_attempt_after_one_sync_and_exits_with_the_first_failure(
        self,
    ):
        harness = self.harness
        harness.write_state("droplet.json", _droplet_state())
        harness.materialize_identity()
        (harness.root / "README.md").write_text("hello\n", encoding="utf-8")
        # Attempt 1 fails with 101, every later attempt passes: a real shell script counts them.
        attempts = harness.state / "attempts"
        scripts = harness.state / "suites"
        scripts.mkdir(exist_ok=True)
        (scripts / "slipfork.sh").write_text(
            f'n=$(cat "{attempts}" 2>/dev/null || echo 0)\n'
            f'echo $((n + 1)) > "{attempts}"\n'
            '[ "$n" -eq 0 ] && exit 101\n'
            "exit 0\n",
            encoding="utf-8",
        )

        result = harness.run("suite", "--repeat", "2", "--", *SUITE_ARGS)

        assert result.code == 101, result.stderr
        calls = harness.ssh_calls()
        suite_calls = [i for i, call in enumerate(calls) if "cargo test -p " in call]
        assert len(suite_calls) == 2, calls
        assert _only(calls, "bash -s unit-sync") and (
            calls.index(_only(calls, "bash -s unit-sync")) < suite_calls[0]
        )
        assert suite_calls[-1] < calls.index(_only(calls, "bash -s daemon-reap-end"))
        lines = result.stdout.splitlines()
        assert any(
            line.startswith("[2/4] run 1/2: failed, exit 101 (") for line in lines
        ), result.stdout
        assert any(line.startswith("[3/4] run 2/2: passed (") for line in lines)
        assert lines[-1] == "2 runs: 1 passed, 1 failed", result.stdout

        # Without `--repeat` the same suite is one run: its code is the exit, and no runs line.
        single = harness.run("suite", "--", *SUITE_ARGS)
        assert single.code == 0, single.stderr
        assert not any("runs:" in line for line in single.stdout.splitlines())
        assert any(
            line.startswith("[2/3] run 1/1: passed (")
            for line in single.stdout.splitlines()
        )


class SuiteEnvelopeTests(unittest.TestCase):
    def test_suite_and_test_build_the_same_line_in_the_same_envelope(self):
        package, test = read_live_suites(REPO_ROOT)[0]
        cargo = cargo_command(live_suite_args(package, test))
        assert cargo.startswith(f"cargo test -p {package} --features {package}/live")
        envelope = suite_command(cargo)
        assert envelope.startswith("/usr/sbin/runuser -u slipfork -- bash -c ")
        for needle in (
            f"cd {REMOTE_TREE}",
            "env -i",
            f"HOME={SUITE_HOME}",
            f"XDG_RUNTIME_DIR={SUITE_RUNTIME_DIR}",
            f"SLIPFORK_TEST_ROOT={SUITE_TEST_ROOT}",
            f"SLIPFORK_WORLD_INIT={REMOTE_TREE}/target/debug/slipfork-world-init",
            cargo,
        ):
            assert needle in envelope, needle


class SuiteOutputTests(unittest.TestCase):
    def test_cargo_command_quotes_every_argument(self):
        assert cargo_command(["-p", "slipfork", "--", "a b;c", "$(id)"]) == (
            "cargo test -p slipfork -- 'a b;c' '$(id)'"
        )

    def test_phase_lines_show_step_total_text_and_elapsed(self):
        assert phase_line(1, 3, "sync the tree to the VM") == (
            "[1/3] sync the tree to the VM"
        )
        assert phase_line(2, 4, "run 1/2: passed", 12.34) == (
            "[2/4] run 1/2: passed (12.3s)"
        )
        assert phase_line(4, 4, "reap", 0.04) == "[4/4] reap (0.0s)"

    def test_summary_line_is_exact_for_every_count(self):
        assert summary_line(3, 2, 1) == "3 runs: 2 passed, 1 failed"
        assert summary_line(2, 2, 0) == "2 runs: 2 passed, 0 failed"


if __name__ == "__main__":
    unittest.main()
