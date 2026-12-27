#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Model-free tests for the job sets (#448): counts, valid definitions, seeds, and prompts a user would write.

uv run --no-project tools/trial/test_jobs.py
"""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from job_model import problems  # noqa: E402
from jobs_held import HELD  # noqa: E402
from jobs_tune import TUNE  # noqa: E402
from trial_projects import PROJECTS, SEEDS  # noqa: E402


class JobSets(unittest.TestCase):
    def test_ids_are_unique_across_both_sets(self) -> None:
        ids = [j.id for j in (*TUNE, *HELD)]
        self.assertEqual(len(ids), len(set(ids)))

    def test_every_job_is_a_valid_definition(self) -> None:
        for job in (*TUNE, *HELD):
            with self.subTest(job=job.id):
                self.assertEqual(problems(job, set(PROJECTS)), [])

    def test_the_held_go_jobs_never_appear_in_the_tune_set(self) -> None:
        self.assertFalse(any(j.project == "go" for j in TUNE))

    def test_every_seeded_job_names_a_seed_the_registry_knows(self) -> None:
        for job in (*TUNE, *HELD):
            if job.seed is not None:
                with self.subTest(job=job.id):
                    self.assertIn((job.project, job.seed), SEEDS)

    def test_each_job_has_a_check_that_reads_the_outcome(self) -> None:
        for job in (*TUNE, *HELD):
            with self.subTest(job=job.id):
                self.assertTrue(
                    any(
                        c.kind
                        in ("file", "absent", "http", "origin", "running", "logs")
                        for c in job.checks
                    )
                )


class Prompts(unittest.TestCase):
    def test_the_validator_refuses_a_prompt_that_names_a_tool(self) -> None:
        from job_model import Check, Job

        bad = Job(
            "t99",
            "tune",
            "notes",
            "feature",
            "Run the slipfork tool.",
            (Check("http", "/x"),),
        )
        self.assertTrue(any("names" in p for p in problems(bad, set(PROJECTS))))

    def test_the_validator_refuses_a_bad_pattern_and_a_crash_without_seed(self) -> None:
        from job_model import Check, Job

        bad = Job(
            "t98", "tune", "notes", "crash", "Fix it.", (Check("file", "a.py", "("),)
        )
        found = problems(bad, set(PROJECTS))
        self.assertTrue(any("pattern" in p for p in found))
        self.assertTrue(any("seeded" in p for p in found))


if __name__ == "__main__":
    unittest.main(verbosity=2)
