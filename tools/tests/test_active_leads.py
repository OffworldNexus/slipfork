"""Tests for `.opencode/bin/active-leads`, the conductor's watchdog over the active leads.

Real throwaway git repos under /var/tmp: real `git init`, real commits with a pinned identity and
backdated dates, real `git worktree add` (one branch per lead, plus detached worktrees), real
backdated file mtimes. The one fake is the `gh` network boundary: a tiny executable `gh` goes first
on PATH, logs its argv and prints a JSON fixture. Every other command is real. The journey boots the
repo once, and every run must make exactly one `gh` call.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from datetime import datetime, timezone
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[2] / ".opencode/bin/active-leads"
GH_FAKE = """#!/bin/sh
# the one fake: the gh network boundary. Logs its argv, then prints the JSON fixture.
echo "$*" >> "$GH_LOG"
exec cat "$GH_FIXTURE"
"""
MINUTE = 60


def git_env(when: int | None = None) -> dict[str, str]:
    """The caller's environment minus any GIT_* leak, with a pinned identity and an optional date."""
    env = {
        key: value for key, value in os.environ.items() if not key.startswith("GIT_")
    }
    env.update(
        GIT_CONFIG_GLOBAL="/dev/null",
        GIT_CONFIG_NOSYSTEM="1",
        GIT_AUTHOR_NAME="Lead Test",
        GIT_AUTHOR_EMAIL="lead@example.invalid",
        GIT_COMMITTER_NAME="Lead Test",
        GIT_COMMITTER_EMAIL="lead@example.invalid",
    )
    if when is not None:
        env.update(GIT_AUTHOR_DATE=f"{when} +0000", GIT_COMMITTER_DATE=f"{when} +0000")
    return env


def git(cwd: Path, *args: str, when: int | None = None) -> None:
    subprocess.run(
        ["git", *args],
        cwd=cwd,
        env=git_env(when),
        check=True,
        capture_output=True,
        text=True,
    )


def iso(epoch: int) -> str:
    return datetime.fromtimestamp(epoch, tz=timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def split_row(line: str) -> list[str]:
    return re.split(r"\s{2,}", line.strip())


def add_worktree(repo: Path, name: str, *, detach: bool = False) -> Path:
    path = repo / ".worktrees" / name
    if detach:
        git(repo, "worktree", "add", "-q", "--detach", str(path), "develop")
    else:
        git(repo, "worktree", "add", "-q", "-b", name, str(path), "develop")
    return path


def commit_file(wt: Path, name: str, minutes_old: int, now: int) -> None:
    (wt / name).write_text(f"{name}\n", encoding="utf-8")
    git(wt, "add", "--", name)
    git(wt, "commit", "-q", "-m", f"work on {name}", when=now - minutes_old * MINUTE)


def backdate(path: Path, minutes_old: int, now: int) -> None:
    stamp = now - minutes_old * MINUTE
    os.utime(path, (stamp, stamp))


def build_repo(repo: Path, now: int) -> None:
    """Develop with one base commit, then one worktree per lead state the journey checks."""
    git(repo, "init", "-q", "-b", "develop")
    (repo / ".opencode/bin").mkdir(parents=True)
    shutil.copy2(SCRIPT, repo / ".opencode/bin/active-leads")
    (repo / "README.md").write_text("base\n", encoding="utf-8")
    git(repo, "add", "--", "README.md")
    git(repo, "commit", "-q", "-m", "base", when=now - 900 * MINUTE)

    # (a) fresh commit and fresh comment: live
    commit_file(add_worktree(repo, "101-fresh"), "a.txt", 0, now)
    # (b) old commit and old modified file: STALE once its comment is old too
    wt = add_worktree(repo, "102-old")
    commit_file(wt, "b.txt", 300, now)
    (wt / "b.txt").write_text("edited\n", encoding="utf-8")
    backdate(wt / "b.txt", 300, now)
    # (c) old commit and old comment, but a fresh untracked file in an old directory: live
    wt = add_worktree(repo, "103-untracked")
    commit_file(wt, "c.txt", 300, now)
    (wt / "notes").mkdir()
    (wt / "notes" / "plan.md").write_text("plan\n", encoding="utf-8")
    backdate(wt / "notes", 300, now)
    # (d) old tree and fresh comment: live
    wt = add_worktree(repo, "104-comment")
    git(
        wt, "commit", "-q", "--allow-empty", "-m", "quiet tree", when=now - 300 * MINUTE
    )
    # not an active issue in the fixture: its worktree must never be listed
    commit_file(add_worktree(repo, "120-closed"), "d.txt", 500, now)
    # detached worktrees name no lead branch: the conductor's _develop, and a detached #107 copy
    add_worktree(repo, "_develop", detach=True)
    add_worktree(repo, "107-detached", detach=True)


def fixture_issues(now: int) -> list[dict]:
    def issue(number: int, title: str, comments_min: list[int]) -> dict:
        comments = [
            {"createdAt": iso(now - minutes * MINUTE), "body": "status"}
            for minutes in comments_min
        ]
        return {
            "number": number,
            "title": title,
            "labels": [{"name": "status:active"}],
            "comments": comments,
        }

    return [
        issue(101, "Fresh lead", [2]),
        issue(102, "Quiet lead", [300]),
        issue(103, "Untracked edits", [300]),
        issue(104, "Talks but tree sits", [3]),
        issue(105, "Task without worktree", [200]),
        issue(106, "Never started", []),
        issue(107, "Detached copy", [200]),
    ]


class ActiveLeadsTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.tmp = Path(tempfile.mkdtemp(prefix="active-leads-", dir="/var/tmp"))
        cls.addClassCleanup(shutil.rmtree, cls.tmp, ignore_errors=True)
        cls.now = int(time.time())
        cls.repo = cls.tmp / "repo"
        cls.repo.mkdir()
        build_repo(cls.repo, cls.now)
        cls.fixture = cls.tmp / "issues.json"
        cls.fixture.write_text(json.dumps(fixture_issues(cls.now)), encoding="utf-8")
        cls.gh_log = cls.tmp / "gh.log"
        fake_bin = cls.tmp / "bin"
        fake_bin.mkdir()
        fake_gh = fake_bin / "gh"
        fake_gh.write_text(GH_FAKE, encoding="utf-8")
        fake_gh.chmod(0o755)
        cls.gh_path = f"{fake_bin}{os.pathsep}{os.environ.get('PATH', '')}"

    def run_watchdog(
        self, *args: str, fixture: Path | None = None
    ) -> subprocess.CompletedProcess[str]:
        self.gh_log.unlink(missing_ok=True)
        env = {
            **git_env(),
            "PATH": self.gh_path,
            "GH_LOG": str(self.gh_log),
            "GH_FIXTURE": str(fixture or self.fixture),
        }
        return subprocess.run(
            [sys.executable, str(self.repo / ".opencode/bin/active-leads"), *args],
            cwd=self.repo,
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )

    def gh_calls(self) -> list[str]:
        if not self.gh_log.exists():
            return []
        return self.gh_log.read_text(encoding="utf-8").splitlines()

    def assert_minutes(self, cell: str, expected: int | None, number: int) -> None:
        if expected is None:
            self.assertEqual(cell, "-", f"#{number}")
        else:
            self.assertLessEqual(
                abs(int(cell) - expected), 2, f"#{number}: {cell} vs {expected}"
            )

    def assert_row(
        self,
        rows: dict[int, list[str]],
        number: int,
        worktree: str | None,
        tree: int | None,
        comment: int | None,
        state: str,
    ) -> None:
        cells = rows[number]
        if worktree is None:
            self.assertEqual(cells[2], "no worktree", f"#{number}")
        else:
            self.assertTrue(cells[2].endswith(f".worktrees/{worktree}"), cells[2])
        self.assert_minutes(cells[3], tree, number)
        self.assert_minutes(cells[4], comment, number)
        self.assertEqual(cells[5], state, f"#{number}")

    def test_table_judges_each_lead_with_one_gh_call(self) -> None:
        done = self.run_watchdog()
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertNotIn("\x1b", done.stdout)  # captured, not a TTY: no colour codes
        calls = self.gh_calls()
        self.assertEqual(
            len(calls), 1, calls
        )  # the cost: one gh call for the whole run
        self.assertIn(
            "issue list -R OffworldNexus/slipfork --label status:active", calls[0]
        )

        lines = done.stdout.splitlines()
        self.assertEqual(lines[-1], "7 active, 3 STALE")
        rows = {int(split_row(line)[0][1:]): split_row(line) for line in lines[1:-1]}
        self.assertEqual(sorted(rows), [101, 102, 103, 104, 105, 106, 107])
        # (a) fresh commit and comment
        self.assert_row(rows, 101, "101-fresh", 0, 2, "live")
        # (b) old commit, old file, old comment
        self.assert_row(rows, 102, "102-old", 300, 300, "STALE")
        # (c) old comment, fresh untracked file
        self.assert_row(rows, 103, "103-untracked", 0, 300, "live")
        # (d) old tree, fresh comment
        self.assert_row(rows, 104, "104-comment", 300, 3, "live")
        # (e) active task with no worktree, old comment
        self.assert_row(rows, 105, None, None, 200, "STALE")
        # no worktree and no comment at all
        self.assert_row(rows, 106, None, None, None, "NO ACTIVITY")
        # a detached #107 copy is not its lead's worktree
        self.assert_row(rows, 107, None, None, 200, "STALE")
        # (f) the non-active worktree and _develop are invisible
        self.assertNotIn("#120", done.stdout)
        self.assertNotIn("120-closed", done.stdout)
        self.assertNotIn("_develop", done.stdout)

    def test_json_is_plain_and_carries_the_same_rows(self) -> None:
        done = self.run_watchdog("--json")
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertNotIn("\x1b", done.stdout)
        rows = {row["number"]: row for row in json.loads(done.stdout)}
        self.assertEqual(sorted(rows), [101, 102, 103, 104, 105, 106, 107])
        self.assertEqual(
            set(rows[102]),
            {
                "number",
                "title",
                "worktree",
                "last_activity_min",
                "last_comment_min",
                "state",
            },
        )
        self.assertEqual(rows[102]["state"], "STALE")
        self.assertLessEqual(abs(rows[102]["last_activity_min"] - 300), 2)
        self.assertEqual(rows[105]["state"], "STALE")
        self.assertIsNone(rows[105]["worktree"])
        self.assertIsNone(rows[105]["last_activity_min"])
        self.assertEqual(rows[106]["state"], "NO ACTIVITY")
        self.assertEqual(len(self.gh_calls()), 1)

    def test_threshold_flag_moves_the_stale_line(self) -> None:
        done = self.run_watchdog("--stale-minutes", "1000")
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(done.stdout.splitlines()[-1], "7 active, 0 STALE")
        self.assertEqual(len(self.gh_calls()), 1)

    def test_usage_errors_and_failed_gh_exit_2_with_a_remedy(self) -> None:
        for args in (["--stale-minutes", "abc"], ["--stale-minutes", "0"], ["--bogus"]):
            with self.subTest(args=args):
                done = self.run_watchdog(*args)
                self.assertEqual(done.returncode, 2, done.stderr)
                first, next_line = done.stderr.splitlines()[:2]
                self.assertTrue(first.startswith("active-leads: "), done.stderr)
                self.assertTrue(next_line.startswith("next: "), done.stderr)
                self.assertEqual(self.gh_calls(), [])  # refused before any gh call

        done = self.run_watchdog(fixture=self.tmp / "missing.json")
        self.assertEqual(done.returncode, 2)
        self.assertIn("`gh issue list` failed", done.stderr)
        self.assertTrue(done.stderr.splitlines()[1].startswith("next: "), done.stderr)


if __name__ == "__main__":
    unittest.main()
