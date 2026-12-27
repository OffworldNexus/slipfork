#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Model-free tests for the host run's time limit (#448): a run past its limit is killed with its group and reports
124; a run inside it reports its own exit code. Real processes; no model, no VM.

uv run --no-project tools/trial/test_host_run.py
"""

from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import host_run  # noqa: E402


class TimeLimit(unittest.TestCase):
    def setUp(self) -> None:
        self.out = Path(tempfile.mkdtemp())

    def test_a_run_past_its_limit_is_killed_and_reports_124(self) -> None:
        rc, timed_out = host_run.run_with_limit(
            ["sleep", "30"], self.out, self.out, 0.5
        )
        self.assertEqual((rc, timed_out), (host_run.EXIT_TIMED_OUT, True))

    def test_a_run_inside_its_limit_reports_its_own_exit_code(self) -> None:
        rc, timed_out = host_run.run_with_limit(
            ["sh", "-c", "exit 3"], self.out, self.out, 30
        )
        self.assertEqual((rc, timed_out), (3, False))

    def test_the_limit_is_420_seconds_and_a_timeout_is_124(self) -> None:
        self.assertEqual(host_run.AGENT_TIMEOUT_SECONDS, 420)
        self.assertEqual(host_run.EXIT_TIMED_OUT, 124)


if __name__ == "__main__":
    unittest.main(verbosity=2)
