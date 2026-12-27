#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Model-free tests for the trial scorer (trial #429): the path mix-up rule and the host-shell rule.

uv run --no-project tools/trial/test_score.py
"""

from __future__ import annotations

import unittest
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import score  # noqa: E402

RUN = "/var/tmp/slipfork-sandbox-trial/smoke-a"


class PathMixUps(unittest.TestCase):
    def test_the_run_folder_is_inside_with_or_without_its_trailing_slash(self) -> None:
        for path in [
            RUN,
            RUN + "/",
            RUN + "/notes-smoke-a",
            RUN + "/notes-smoke-a/api/app.py",
        ]:
            with self.subTest(path=path):
                self.assertFalse(score.is_mixup(path, RUN))

    def test_a_sibling_that_shares_the_prefix_is_outside(self) -> None:
        self.assertTrue(score.is_mixup(RUN + "x/notes", RUN))

    def test_other_absolute_paths_and_parent_segments_are_outside(self) -> None:
        for path in [
            "/etc/hosts",
            "/var/tmp/slipfork-sandbox-trial",
            RUN + "/../other",
            "../notes",
        ]:
            with self.subTest(path=path):
                self.assertTrue(score.is_mixup(path, RUN))

    def test_relative_paths_inside_the_checkout_are_not_mix_ups(self) -> None:
        self.assertFalse(score.is_mixup("api/app.py", RUN))
        self.assertFalse(score.is_mixup(".", RUN))


class HostShell(unittest.TestCase):
    def test_tests_installs_and_runs_on_the_host_count(self) -> None:
        for command in [
            "uv run pytest -q",
            "pip install httpx",
            "python3 app.py",
            "npm test",
        ]:
            with self.subTest(command=command):
                self.assertTrue(score.is_host_shell("bash", command))

    def test_each_segment_of_a_chain_is_checked(self) -> None:
        for command in [
            "git status && uv run pytest -q",
            "cd api && uv add httpx",
            "ls || python3 app.py",
            "git log -1; npm test",
            "git diff | uv run python -c 'print(1)'",
        ]:
            with self.subTest(command=command):
                self.assertTrue(score.is_host_shell("bash", command))
        for command in [
            "git add api/app.py && git commit -m 'add health'",
            "git log --oneline | head -3",
            "cat api/app.py | tail -3",
            "gh pr view 1 || git status",
        ]:
            with self.subTest(command=command):
                self.assertFalse(score.is_host_shell("bash", command))

    def test_git_and_gh_do_not_count_and_slipfork_tools_do_not_count(self) -> None:
        self.assertFalse(score.is_host_shell("bash", 'git commit -m "add health"'))
        self.assertFalse(score.is_host_shell("bash", "gh pr view 1"))
        self.assertFalse(score.is_host_shell("slipfork_exec", "uv run pytest"))
        self.assertFalse(score.is_host_shell("read", "cat app.py"))


if __name__ == "__main__":
    unittest.main(verbosity=2)
