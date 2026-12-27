#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Model-free tests for the circuit breaker (#448): streaks of valid and invalid runs, the trip message, the
acknowledgement and the streaks kept across a resumed batch.

uv run --no-project tools/trial/test_breaker.py
"""

from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from breaker import Breaker, check_key  # noqa: E402


def valid_run(*fails: tuple[str, str]) -> dict[str, object]:
    """A valid verdict whose listed checks failed, as (check description, detail)."""
    checks = [{"check": c, "ok": False, "detail": d} for c, d in fails]
    return {"valid": True, "checks": checks, "reasons": []}


def invalid_run(reason: str) -> dict[str, object]:
    return {"valid": False, "checks": [], "reasons": [reason]}


class Streaks(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp())
        self.path = self.tmp / "breaker.json"

    def test_a_check_key_drops_the_target_and_keeps_the_way(self) -> None:
        self.assertEqual(
            check_key({"check": 'http /a "x"', "detail": "status 0: 'no answer'"}),
            "http: status 0",
        )
        self.assertEqual(
            check_key(
                {"check": "running web,worker", "detail": "not running: ['worker']"}
            ),
            "running: not running",
        )

    def test_three_valid_runs_in_a_row_with_the_same_check_failing_the_same_way_trip_it(
        self,
    ) -> None:
        breaker = Breaker(self.path)
        self.assertIsNone(breaker.record("r1", valid_run(("http /a", "status 0: 'x'"))))
        self.assertIsNone(breaker.record("r2", valid_run(("http /b", "status 0: 'y'"))))
        stop = breaker.record("r3", valid_run(("http /c", "status 0: 'z'")))
        self.assertIsNotNone(stop)
        self.assertIn("http: status 0", stop or "")
        self.assertIn("r1, r2, r3", stop or "")
        self.assertIn('--acknowledge "http: status 0"', stop or "")

    def test_a_run_where_the_check_passes_breaks_the_streak(self) -> None:
        breaker = Breaker(self.path)
        breaker.record("r1", valid_run(("http /a", "status 0: 'x'")))
        breaker.record("r2", valid_run(("http /b", "status 0: 'y'")))
        self.assertIsNone(
            breaker.record(
                "r3",
                {
                    "valid": True,
                    "checks": [{"check": "http /c", "ok": True, "detail": ""}],
                    "reasons": [],
                },
            )
        )
        self.assertIsNone(breaker.record("r4", valid_run(("http /d", "status 0: 'z'"))))

    def test_the_same_check_failing_another_way_is_a_different_streak(self) -> None:
        breaker = Breaker(self.path)
        breaker.record("r1", valid_run(("http /a", "status 0: 'x'")))
        breaker.record("r2", valid_run(("http /b", "status 500: 'x'")))
        self.assertIsNone(breaker.record("r3", valid_run(("http /c", "status 0: 'z'"))))

    def test_an_invalid_run_starts_the_valid_count_again(self) -> None:
        breaker = Breaker(self.path)
        breaker.record("r1", valid_run(("http /a", "status 0: 'x'")))
        breaker.record("r2", valid_run(("http /b", "status 0: 'y'")))
        breaker.record(
            "r3", invalid_run("not live after the agent ran: world state 'failed'")
        )
        self.assertIsNone(breaker.record("r4", valid_run(("http /d", "status 0: 'z'"))))

    def test_three_invalid_runs_for_the_same_reason_trip_and_different_reasons_do_not(
        self,
    ) -> None:
        breaker = Breaker(self.path)
        breaker.record("r1", invalid_run("the agent did not run: x"))
        breaker.record("r2", invalid_run("the agent did not run: y"))
        stop = breaker.record("r3", invalid_run("the agent did not run: z"))
        self.assertIn("the agent did not run", stop or "")
        other = Breaker(self.tmp / "other.json")
        other.record("r1", invalid_run("the agent did not run: x"))
        other.record("r2", invalid_run("not live after the agent ran: y"))
        self.assertIsNone(other.record("r3", invalid_run("the agent did not run: z")))

    def test_a_valid_run_restarts_the_invalid_count(self) -> None:
        breaker = Breaker(self.path)
        breaker.record("r1", invalid_run("the agent did not run: x"))
        breaker.record("r2", invalid_run("the agent did not run: y"))
        breaker.record("r3", valid_run())
        self.assertIsNone(breaker.record("r4", invalid_run("the agent did not run: z")))


class Resume(unittest.TestCase):
    def setUp(self) -> None:
        self.path = Path(tempfile.mkdtemp()) / "breaker.json"

    def test_the_streak_survives_a_restart_of_the_batch(self) -> None:
        Breaker(self.path).record("r1", valid_run(("http /a", "status 0: 'x'")))
        Breaker(self.path).record("r2", valid_run(("http /b", "status 0: 'y'")))
        stop = Breaker(self.path).record("r3", valid_run(("http /c", "status 0: 'z'")))
        self.assertIsNotNone(stop)

    def test_a_tripped_breaker_is_cleared_only_by_its_own_key(self) -> None:
        breaker = Breaker(self.path)
        for label in ("r1", "r2", "r3"):
            breaker.record(label, valid_run(("http /a", "status 0: 'x'")))
        self.assertFalse(Breaker(self.path).acknowledge("running: not running"))
        self.assertTrue(Breaker(self.path).acknowledge("http: status 0"))
        reloaded = Breaker(self.path)
        self.assertIsNone(reloaded.tripped)
        self.assertIsNone(
            reloaded.record("r4", valid_run(("http /a", "status 0: 'x'")))
        )
        self.assertIsNone(
            reloaded.record("r5", valid_run(("http /a", "status 0: 'x'")))
        )


if __name__ == "__main__":
    unittest.main(verbosity=2)
