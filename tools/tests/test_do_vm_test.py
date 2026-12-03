"""`do_vm.py test`: suite names, serialized streaming, fail-closed preflight, unit checks."""

from __future__ import annotations

import shutil
import unittest

from do_vm_support import HarnessCase, REPO_ROOT, _droplet_state, _lines, _only
from do_vm.config import HarnessError
from do_vm.suite import read_live_suites, suite_test_path


class TestCommandTests(HarnessCase):
    def test_test_names_missing_suites_and_nodes(self):
        harness = self.harness
        # The suite list comes from the Makefile, so the harness root needs one to read it.
        shutil.copyfile(REPO_ROOT / "Makefile", harness.root / "Makefile")
        result = harness.run("test")
        assert result.code == 2
        package, test = read_live_suites(REPO_ROOT)[0]
        for needle in (
            f"{package}/{test}",
            f"crates/{package}/tests/{test}.rs",
            "next: fix LIVE_SUITES",
        ):
            assert needle in result.stderr
        assert harness.ssh_calls() == []

    def test_test_streams_every_suite_serialized_and_stops_at_first_failure(self):
        harness = self.harness
        harness.suite_files()
        harness.write_state("droplet.json", _droplet_state())
        harness.materialize_identity()
        harness.suite_exits("slipfork", 101)
        harness.suite_exits("slipfork-world", 101)
        failed = harness.run("test")
        assert failed.code == 101
        suites = _lines(harness.state / "suites.log")
        assert len(suites) == 1
        package, test = read_live_suites(REPO_ROOT)[0]
        assert (
            f"cargo test -p {package} --features {package}/live --test {test}"
        ) in suites[0]
        assert "-- --test-threads=1" in suites[0]
        assert "--nocapture" not in suites[0]
        assert "HOME=/var/lib/slipfork/home" in suites[0]
        assert "TMPDIR=/var/lib/slipfork/home/tmp" in suites[0]
        assert "XDG_RUNTIME_DIR=/dev/shm/slipfork-runtime" in suites[0]
        assert "SLIPFORK_TEST_ROOT=/var/lib/slipfork" in suites[0]
        assert "SLIPFORK_TEST_ROOT=/var/lib/slipfork/t" not in suites[0]
        assert "runuser -u slipfork" in suites[0]
        assert any("command -v docker" in call for call in harness.ssh_calls())

        (harness.state / "suites.log").unlink()
        harness.clear_suites()
        ok = harness.run("test")
        assert ok.code == 0, ok.stderr
        reset = (harness.state / "store-reset.sh").read_text(encoding="utf-8")
        assert "/var/lib/slipfork/.slipfork-store" in reset
        assert "/var/lib/slipfork/t" not in reset
        assert "subvolume delete -R" not in reset
        assert not any(
            "btrfs" in line and "|| true" in line for line in reset.splitlines()
        )
        assert 'btrfs subvolume delete "$_target"' in reset
        assert not any(
            "btrfs subvolume delete" in line and "|| true" in line
            for line in reset.splitlines()
        )
        suites = _lines(harness.state / "suites.log")
        assert len(suites) == len(read_live_suites(REPO_ROOT)) > 0
        expected = [
            f"cargo test -p {package} --features {package}/live "
            f"--test {test} -- --test-threads=1"
            for package, test in read_live_suites(REPO_ROOT)
        ]
        for command, needle in zip(suites, expected, strict=True):
            assert needle in command

    def test_test_fails_closed_when_remote_suite_is_missing(self):
        harness = self.harness
        harness.suite_files()
        harness.write_state("droplet.json", _droplet_state())
        harness.materialize_identity()
        result = harness.run("test", env={"SCRIPT_REMOTE_SUITE_EXIT": "1"})
        assert result.code == 2
        assert "run `tools/do_vm.py sync` first" in result.stderr
        assert not (harness.state / "suites.log").exists()

    def test_test_fails_closed_when_cargo_is_too_old(self):
        harness = self.harness
        harness.suite_files()
        harness.write_state("droplet.json", _droplet_state())
        harness.materialize_identity()
        result = harness.run(
            "test",
            env={"SCRIPT_CARGO_VERSION": "cargo 1.93.0 (0000000 2025-11-01)"},
        )
        assert result.code == 2
        assert "older than 1.94.0" in result.stderr
        assert not (harness.state / "suites.log").exists()

    def test_test_fails_closed_when_the_toolchain_is_not_a_noop_on_the_vm(self):
        harness = self.harness
        harness.suite_files()
        harness.write_state("droplet.json", _droplet_state())
        harness.materialize_identity()
        result = harness.run(
            "test",
            env={
                "SCRIPT_TOOLCHAIN_NOOP_STDOUT": "toolchain: installed node v22.20.0 and pnpm 12.25.1",
            },
        )
        assert result.code == 2
        assert "already installed" in result.stderr
        assert not (harness.state / "suites.log").exists()

    def test_test_builds_and_installs_before_the_suites(self):
        harness = self.harness
        harness.suite_files()
        harness.write_state("droplet.json", _droplet_state())
        harness.materialize_identity()
        result = harness.run("test")
        assert result.code == 0, result.stderr
        calls = harness.ssh_calls()
        build = calls.index(
            _only(
                calls,
                "cargo build -p slipfork -p slipfork-world --bin slipfork --bin slipfork-world-init",
            )
        )
        install = calls.index(_only(calls, "bash -s product-install"))
        toolchain = calls.index(_only(calls, "bash -s toolchain-noop"))
        assert toolchain < build < install
        assert (harness.state / "toolchain-noop.sh").read_text(encoding="utf-8").count(
            "slipfork_toolchain_current() {"
        ) == 1
        assert "runuser -u slipfork" in calls[build]
        assert "HOME=/var/lib/slipfork/home" in calls[build]
        assert len(_lines(harness.state / "suites.log")) == len(
            read_live_suites(REPO_ROOT)
        )

    def test_test_checks_the_user_unit_after_the_suites_on_success_and_on_failure(self):
        harness = self.harness
        harness.suite_files()
        harness.write_state("droplet.json", _droplet_state())
        harness.materialize_identity()
        result = harness.run("test")
        assert result.code == 0, result.stderr
        calls = harness.ssh_calls()
        last_suite = max(
            index for index, call in enumerate(calls) if "cargo test -p " in call
        )
        check = calls.index(_only(calls, "bash -s unit-active-test"))
        assert last_suite < check, "the unit check runs after the suite loop"
        rendered = (harness.state / "unit-active-test.sh").read_text(encoding="utf-8")
        assert "_sstate=$(_u is-active slipfork" in rendered
        assert "after test" in rendered

        harness.suite_exits("slipfork", 101)
        harness.suite_exits("slipfork-world", 101)
        failed = harness.run("test")
        assert failed.code == 101, "a failed suite still returns its own code"
        assert "_sstate=$(_u is-active slipfork" in (
            harness.state / "unit-active-test.sh"
        ).read_text(encoding="utf-8")
        harness.clear_suites()

    def test_test_reaps_leaked_daemons_before_the_store_reset(self):
        harness = self.harness
        harness.suite_files()
        harness.write_state("droplet.json", _droplet_state())
        harness.materialize_identity()
        result = harness.run("test")
        assert result.code == 0, result.stderr
        calls = harness.ssh_calls()
        # Exact end match: `bash -s daemon-reap-end` (the end-of-run reap) also contains the prefix.
        reap = calls.index(next(c for c in calls if c.endswith("bash -s daemon-reap")))
        reset = calls.index(_only(calls, "bash -s store-reset"))
        assert reap < reset


class LiveSuiteSourceTests(unittest.TestCase):
    """`cmd_test` takes its suites from the Makefile `LIVE_SUITES` (real make, real crates)."""

    def test_every_live_suite_resolves_to_a_test_file(self):
        suites = read_live_suites(REPO_ROOT)
        assert suites, "LIVE_SUITES must not be empty"
        for package, test in suites:
            path = suite_test_path(REPO_ROOT, package, test)
            assert (REPO_ROOT / path).is_file(), path

    def test_flat_and_directory_suites_both_resolve(self):
        assert suite_test_path(REPO_ROOT, "slipfork", "image_rpc") == (
            "crates/slipfork/tests/image_rpc/main.rs"
        )
        assert suite_test_path(REPO_ROOT, "slipfork", "dead_root_btrfs") == (
            "crates/slipfork/tests/dead_root_btrfs.rs"
        )

    def test_a_missing_suite_fails_closed_with_a_next_line(self):
        with self.assertRaises(HarnessError) as raised:
            suite_test_path(REPO_ROOT, "slipfork", "no_such_live_suite")
        assert "next:" in str(raised.exception)


if __name__ == "__main__":
    unittest.main()
