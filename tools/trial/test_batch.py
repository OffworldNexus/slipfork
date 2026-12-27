#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Model-free tests for the batch (#448): labels, resume decisions, selection and the base builder's refusals.

uv run --no-project tools/trial/test_batch.py
"""

from __future__ import annotations

import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import run_batch  # noqa: E402
import trial_projects  # noqa: E402
from job_model import Check, Job  # noqa: E402


class Labels(unittest.TestCase):
    def test_a_label_names_the_arm_the_job_the_model_and_the_repeat(self) -> None:
        self.assertEqual(
            run_batch.label_for("today", "t06", "claude-agent/haiku", 2),
            "today-t06-haiku-r2",
        )

    def test_a_long_arm_or_label_is_refused(self) -> None:
        with self.assertRaises(ValueError):
            run_batch.label_for("averylongarm", "t06", "a/b", 1)
        with self.assertRaises(ValueError):
            run_batch.label_for("Bad_Arm", "t06", "a/b", 1)

    def test_the_labels_of_a_plan_are_unique(self) -> None:
        jobs = run_batch.select_jobs("tune", [], [])
        specs = run_batch.plan(
            ["today"], jobs, ["claude-agent/haiku", "claude-agent/sonnet"], 2
        )
        self.assertEqual(len({s.label for s in specs}), len(specs))
        self.assertEqual(len(specs), 15 * 2 * 2)


class Arms(unittest.TestCase):
    def test_an_arm_is_name_equals_plugin_and_a_bad_or_repeated_arm_is_refused(
        self,
    ) -> None:
        self.assertEqual(
            run_batch.parse_arms(["today=pkg/a", "recipe=pkg/b"]),
            {"today": "pkg/a", "recipe": "pkg/b"},
        )
        for bad in (["today"], ["today="], ["Bad=x"], ["today=a", "today=b"]):
            with self.assertRaises(ValueError, msg=str(bad)):
                run_batch.parse_arms(bad)

    def test_the_plan_interleaves_rep_job_model_and_arm(self) -> None:
        jobs = run_batch.select_jobs("tune", ["t06", "t15"], [])
        specs = run_batch.plan(["today", "recipe"], jobs, ["claude-agent/haiku"], 2)
        order = [(s.rep, s.job.id, s.arm) for s in specs]
        self.assertEqual(
            order[:4],
            [
                (1, "t06", "today"),
                (1, "t06", "recipe"),
                (1, "t15", "today"),
                (1, "t15", "recipe"),
            ],
        )
        self.assertEqual(order[4], (2, "t06", "today"))
        self.assertEqual(len({s.label for s in specs}), 8)


class Resume(unittest.TestCase):
    def test_a_valid_verdict_is_skipped_and_an_invalid_one_is_run_again(self) -> None:
        self.assertEqual(run_batch.decide(None), "run")
        self.assertEqual(run_batch.decide({"valid": True, "job_ok": True}), "skip")
        self.assertEqual(run_batch.decide({"valid": True, "job_ok": False}), "skip")
        self.assertEqual(run_batch.decide({"valid": False, "job_ok": False}), "rerun")

    def test_the_outcome_text_names_the_reasons_of_an_invalid_run(self) -> None:
        self.assertEqual(
            run_batch.outcome_of({"valid": True, "job_ok": True}), "finished"
        )
        self.assertEqual(
            run_batch.outcome_of({"valid": True, "job_ok": False}),
            "valid, job not finished",
        )
        self.assertTrue(
            run_batch.outcome_of({"valid": False, "reasons": ["not live"]}).startswith(
                "invalid: not live"
            )
        )


class Selection(unittest.TestCase):
    def test_ids_keep_their_order_and_an_unknown_id_is_refused(self) -> None:
        self.assertEqual(
            [j.id for j in run_batch.select_jobs("tune", ["t06", "t01"], [])],
            ["t06", "t01"],
        )
        with self.assertRaises(ValueError):
            run_batch.select_jobs("tune", ["t99"], [])

    def test_the_sets_and_the_projects_filter(self) -> None:
        self.assertEqual(len(run_batch.select_jobs("held", [], [])), 10)
        self.assertTrue(
            all(j.project == "go" for j in run_batch.select_jobs("held", [], ["go"]))
        )
        self.assertEqual(len(run_batch.select_jobs("all", [], [])), 25)


class Projects(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp())

    def tearDown(self) -> None:
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_a_base_carries_the_trial_identity_and_the_seeded_fault(self) -> None:
        base = trial_projects.build_base("node", "crash", bases=self.tmp / "bases")
        log = subprocess.run(
            ["git", "log", "--format=%ae%n%ce"],
            cwd=base,
            capture_output=True,
            text=True,
            check=True,
        ).stdout
        self.assertEqual(set(log.split()), {trial_projects.TRIAL_ADDRESS})
        self.assertIn("seeded fault", (base / "server.js").read_text(encoding="utf-8"))
        ignored = (base / ".gitignore").read_text(encoding="utf-8").splitlines()
        self.assertIn(".opencode/", ignored)

    def test_a_plain_base_is_reused_and_has_no_seed(self) -> None:
        first = trial_projects.build_base("go", None, bases=self.tmp / "bases")
        second = trial_projects.build_base("go", None, bases=self.tmp / "bases")
        self.assertEqual(first, second)
        self.assertNotIn(
            "LEDGER_LIMIT",
            (first / "cmd" / "web" / "main.go").read_text(encoding="utf-8"),
        )

    def test_an_address_other_than_the_trial_one_is_a_leak(self) -> None:
        leaks = trial_projects.find_leaks(
            {"pyproject.toml": 'authors = ["Someone <someone@example.org>"]'}, []
        )
        self.assertEqual(leaks, ["pyproject.toml"])
        self.assertEqual(
            trial_projects.find_leaks(
                {"a.txt": "trial@slipfork.invalid"}, ["trial@slipfork.invalid"]
            ),
            [],
        )
        self.assertEqual(
            trial_projects.find_leaks({}, ["someone@example.org"]),
            ["git log: someone@example.org"],
        )

    def test_a_lock_file_version_is_not_an_address(self) -> None:
        self.assertEqual(
            trial_projects.find_leaks({"pnpm-lock.yaml": "'@sveltejs/kit@2.20.0'"}, []),
            [],
        )

    def test_a_seed_that_does_not_match_once_is_refused(self) -> None:
        base = self.tmp / "base"
        base.mkdir()
        (base / "server.js").write_text("nothing here\n", encoding="utf-8")
        with self.assertRaises(RuntimeError):
            trial_projects.apply_seed(base, "node", "crash")


if __name__ == "__main__":
    unittest.main(verbosity=2)
