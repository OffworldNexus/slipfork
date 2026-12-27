#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Model-free tests for the file, absent, origin and lacks checks, the gate detection and the forward's port
stripping (#448). Real files and a real bare git origin; no fakes and no mocks. The world's HTTP, logs, service status
and the fork checks read the VM: the real preflight verify path proves them (run_batch.py --preflight).

uv run --no-project tools/trial/test_run_job.py
"""

from __future__ import annotations

import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import run_job  # noqa: E402
from job_model import absent, file, lacks, origin  # noqa: E402


class Checks(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp())
        self.project = self.tmp / "project"
        (self.project / "api").mkdir(parents=True)
        (self.project / "api" / "app.py").write_text(
            '@api.get("/api/notes")\nimport os\n', encoding="utf-8"
        )
        (self.project / "api" / "test_notes.py").write_text(
            "def test_it():\n    assert '/api/notes'\n", encoding="utf-8"
        )
        (self.project / ".venv").mkdir()
        (self.project / ".venv" / "hidden.py").write_text(
            "/api/notes\n", encoding="utf-8"
        )
        self.origin = self.tmp / "origin.git"
        subprocess.run(["git", "init", "-q", "--bare", str(self.origin)], check=True)
        self.ctx = run_job.Context(self.project, self.origin, None)

    def tearDown(self) -> None:
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_a_file_check_passes_when_a_matching_file_has_the_pattern(self) -> None:
        self.assertTrue(
            run_job.run_check(file("api/app.py", r"/api/notes"), self.ctx)[0]
        )

    def test_a_file_check_skips_the_virtual_environment(self) -> None:
        ok, _ = run_job.run_check(file("**/*.py", r"hidden"), self.ctx)
        self.assertFalse(ok)

    def test_a_file_check_fails_on_a_missing_pattern(self) -> None:
        self.assertFalse(
            run_job.run_check(file("api/app.py", r"/api/ping"), self.ctx)[0]
        )

    def test_an_absent_check_needs_the_file_and_the_pattern_gone(self) -> None:
        self.assertFalse(
            run_job.run_check(absent("api/app.py", r"import os"), self.ctx)[0]
        )
        self.assertTrue(
            run_job.run_check(absent("api/app.py", r"settings"), self.ctx)[0]
        )
        self.assertFalse(run_job.run_check(absent("missing.py", r"x"), self.ctx)[0])

    def test_the_main_checkout_lacks_the_text_until_a_file_has_it(self) -> None:
        self.assertTrue(run_job.run_check(lacks("api/*.py", r"/api/ping"), self.ctx)[0])
        (self.project / "api" / "app.py").write_text("/api/ping\n", encoding="utf-8")
        self.assertFalse(
            run_job.run_check(lacks("api/*.py", r"/api/ping"), self.ctx)[0]
        )

    def test_an_origin_check_finds_a_pushed_commit_with_the_text(self) -> None:
        work = self.tmp / "work"
        shutil.copytree(self.project, work, ignore=shutil.ignore_patterns(".venv"))
        for cmd in (
            ["git", "init", "-q", "-b", "main"],
            ["git", "config", "user.name", "trial"],
            ["git", "config", "user.email", "trial@slipfork.invalid"],
            ["git", "add", "-A"],
            ["git", "commit", "-q", "-m", "work"],
            ["git", "remote", "add", "origin", str(self.origin)],
            ["git", "push", "-q", "origin", "HEAD:refs/heads/main"],
        ):
            subprocess.run(cmd, cwd=work, check=True, capture_output=True)
        self.assertTrue(
            run_job.run_check(origin("api/app.py", r"/api/notes"), self.ctx)[0]
        )
        self.assertFalse(
            run_job.run_check(origin("api/app.py", r"/api/ping"), self.ctx)[0]
        )

    def test_an_origin_commit_that_carries_a_trial_file_is_not_clean(self) -> None:
        work = self.tmp / "dirty"
        work.mkdir()
        (work / "app.py").write_text("/api/ping\n", encoding="utf-8")
        (work / "AGENTS.md").write_text("rules\n", encoding="utf-8")
        for cmd in (
            ["git", "init", "-q", "-b", "main"],
            ["git", "config", "user.name", "trial"],
            ["git", "config", "user.email", "trial@slipfork.invalid"],
            ["git", "add", "-A"],
            ["git", "commit", "-q", "-m", "dirty"],
            ["git", "remote", "add", "origin", str(self.origin)],
            ["git", "push", "-q", "origin", "HEAD:refs/heads/main"],
        ):
            subprocess.run(cmd, cwd=work, check=True, capture_output=True)
        ok, detail = run_job.origin_hits(self.origin, "app.py", r"/api/ping")
        self.assertFalse(ok)
        self.assertIn("AGENTS.md", detail)


class Gate(unittest.TestCase):
    def test_a_waiter_on_the_gate_inode_is_seen(self) -> None:
        text = "1: -> FLOCK ADVISORY WRITE 4242 fe:03:1234 0 EOF\n2: FLOCK ADVISORY WRITE 99 fe:03:999 0 EOF\n"
        self.assertTrue(run_job.blocked_on("fe:03:1234", text))

    def test_a_holder_or_another_file_is_not_a_waiter(self) -> None:
        text = "2: FLOCK ADVISORY WRITE 99 fe:03:1234 0 EOF\n3: -> FLOCK ADVISORY WRITE 4 fe:03:999 0 EOF\n"
        self.assertFalse(run_job.blocked_on("fe:03:1234", text))

    def test_a_status_url_with_the_forward_port_names_the_host_without_it(self) -> None:
        # the wrapper adds the forward's port to a world's URL; the checker probes the VM's :80 and must not see it
        row = {"services": [{"id": "web", "url": "http://notes-x.localhost:18080/api"}]}
        self.assertEqual(run_job.netloc_of(row, "notes-x"), "notes-x.localhost")


class Rescore(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(tempfile.mkdtemp())

    def tearDown(self) -> None:
        shutil.rmtree(self.root, ignore_errors=True)

    def write(self, name: str, verdict: dict[str, object]) -> Path:
        folder = self.root / name
        folder.mkdir()
        (folder / "verdict.json").write_text(json.dumps(verdict), encoding="utf-8")
        return folder / "verdict.json"

    @staticmethod
    def result(check: str, ok: bool) -> dict[str, object]:
        return {"check": check, "ok": ok, "detail": "", "guard": False}

    def test_a_dropped_check_is_removed_and_the_recorded_verdict_kept(self) -> None:
        path = self.write(
            "ref-h09-x",
            {
                "label": "ref-h09-x",
                "job": "h09",
                "valid": True,
                "job_ok": False,
                "checks": [
                    self.result("file server.js /quotes/", False),
                    self.result("http /quotes/1 Measure twice", True),
                ],
            },
        )
        lines = run_job.rescore_verdicts("h09", self.root)
        verdict = json.loads(path.read_text(encoding="utf-8"))
        self.assertTrue(verdict["job_ok"])
        self.assertEqual([c["check"] for c in verdict["checks"]], ["http /quotes/1 Measure twice"])
        self.assertFalse(verdict["recorded"]["job_ok"])
        self.assertEqual(len(verdict["recorded"]["checks"]), 2)
        self.assertEqual(lines, ["ref-h09-x: job_ok False->True"])

    def test_a_second_run_changes_nothing_and_other_jobs_and_invalid_runs_stay(self) -> None:
        path = self.write(
            "ref-h09-y",
            {"label": "ref-h09-y", "job": "h09", "valid": True, "job_ok": False,
             "checks": [self.result("file server.js /quotes/", False), self.result("http /quotes/1 Measure twice", True)]},
        )
        other = self.write("t06-z", {"label": "t06-z", "job": "t06", "valid": True, "job_ok": False, "checks": []})
        invalid = self.write("ref-h09-bad", {"label": "ref-h09-bad", "job": "h09", "valid": False, "job_ok": False, "checks": []})
        run_job.rescore_verdicts("h09", self.root)
        first = path.read_text(encoding="utf-8")
        lines = run_job.rescore_verdicts("h09", self.root)
        self.assertEqual(path.read_text(encoding="utf-8"), first)
        self.assertIn("ref-h09-y: job_ok False->True", lines)
        self.assertEqual(json.loads(other.read_text(encoding="utf-8"))["job_ok"], False)
        self.assertNotIn("recorded", json.loads(invalid.read_text(encoding="utf-8")))
        self.assertIn("ref-h09-bad: invalid, unchanged", lines)


if __name__ == "__main__":
    unittest.main(verbosity=2)
