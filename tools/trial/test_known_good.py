#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Model-free tests for the known-good solutions (#448): each names its own project's jobs, and its file and absent
checks fail on the untouched base and pass once the solution is written. The http, running, logs and origin checks
need a live world and are the preflight's (run_batch.py --preflight).

uv run --no-project tools/trial/test_known_good.py
"""

from __future__ import annotations

import shutil
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import run_job  # noqa: E402
from jobs_held import HELD  # noqa: E402
from jobs_tune import TUNE  # noqa: E402
from known_good import SOLUTIONS  # noqa: E402
from trial_projects import COPY_SKIP, FIXTURES, apply_seed  # noqa: E402

JOBS = {job.id: job for job in (*TUNE, *HELD)}
STATIC = ("file", "absent")


class KnownGood(unittest.TestCase):
    def test_each_solution_names_jobs_of_its_own_project_and_its_seed_where_they_have_one(
        self,
    ) -> None:
        for solution in SOLUTIONS:
            self.assertTrue(solution.files(), solution.name)
            for job_id in solution.jobs:
                self.assertEqual(JOBS[job_id].project, solution.project, job_id)
                if JOBS[job_id].seed is not None:
                    self.assertEqual(JOBS[job_id].seed, solution.seed, job_id)

    def test_the_static_checks_fail_on_the_base_and_pass_with_the_solution(
        self,
    ) -> None:
        for solution in SOLUTIONS:
            with tempfile.TemporaryDirectory() as tmp:
                base = Path(tmp) / "base"
                shutil.copytree(
                    FIXTURES / solution.project,
                    base,
                    ignore=shutil.ignore_patterns(*COPY_SKIP),
                )
                apply_seed(base, solution.project, solution.seed)
                checks = [
                    check
                    for job_id in solution.jobs
                    for check in JOBS[job_id].checks
                    if check.kind in STATIC
                ]
                if not checks:  # a solution whose jobs have only live checks (node: origin and http)
                    continue
                untouched = run_job.Context(base, Path(tmp), None)
                for check in checks:
                    self.assertFalse(
                        run_job.run_check(check, untouched)[0],
                        f"{solution.name}: {check.describe()} passes untouched",
                    )
                for rel in solution.files():
                    (base / rel).parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(solution.root / rel, base / rel)
                written = run_job.Context(base, Path(tmp), None)
                for check in checks:
                    ok, detail = run_job.run_check(check, written)
                    self.assertTrue(
                        ok, f"{solution.name}: {check.describe()}: {detail}"
                    )


if __name__ == "__main__":
    unittest.main(verbosity=2)
