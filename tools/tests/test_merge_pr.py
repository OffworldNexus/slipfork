"""Tests for `.opencode/bin/merge-pr` against a real git repository.

`git` is real: a bare `origin` with a real `develop`, a clone the script runs in, and branches
pushed to it. `gh` is the one boundary fixture: it stands in for the GitHub API (PR metadata,
checks, CI runs and the merge). The fixture serves raw JSON and pipes it through `jq` with the very
`--jq` expression merge-pr passes, so the script's own projection runs. No network is used.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
MERGE_PR = REPO_ROOT / ".opencode" / "bin" / "merge-pr"

# Answers the `gh` calls merge-pr makes. PR metadata comes from $FAKE_GH_DIR/pr-<n>.env (key=value
# lines), develop's CI runs from $FAKE_GH_DIR/runs.json (all green when absent). `pr merge` is
# logged to $FAKE_GH_DIR/merge.log instead of merging anything.
GH_FIXTURE = """#!/usr/bin/env bash
set -euo pipefail
dir="$FAKE_GH_DIR"
all="$*"
verb="$1 $2"
pr="$3"
fields=""
jqexpr=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --json) fields="$2"; shift 2 ;;
    --jq) jqexpr="$2"; shift 2 ;;
    *) shift ;;
  esac
done
case "$verb" in
  "pr view")
    json="{"
    sep=""
    IFS=, read -ra names <<<"$fields"
    for name in "${names[@]}"; do
      value=$(sed -n "s/^$name=//p" "$dir/pr-$pr.env")
      if [[ "$name" == "isDraft" ]]; then literal="$value"; else literal="\\"$value\\""; fi
      json+="$sep\\"$name\\":$literal"
      sep=","
    done
    printf '%s}\\n' "$json" | jq -r "$jqexpr"
    ;;
  "pr checks") printf '[{"bucket":"pass"}]\\n' | jq -r "$jqexpr" ;;
  "run list")
    runs='[{"status":"completed","conclusion":"success"}]'
    if [[ -f "$dir/runs.json" ]]; then runs=$(cat "$dir/runs.json"); fi
    printf '%s\\n' "$runs" | jq -r "$jqexpr"
    ;;
  "pr merge") echo "$all" >>"$dir/merge.log" ;;
  *) echo "fake gh: unexpected call: $all" >&2; exit 1 ;;
esac
"""

GIT_ENV = {"GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1"}
GIT_IDENTITY = (
    "-c", "user.name=Test",
    "-c", "user.email=test@example.com",
    "-c", "commit.gpgsign=false",
)  # fmt: skip
UNFETCHED_SHA = "deadbeef" * 5
RED_RUNS = [
    {"status": "in_progress", "conclusion": ""},
    {"status": "completed", "conclusion": "failure"},
]
RED_MESSAGE = (
    "develop is red (latest completed CI run failed); next: fix develop first "
    "(a fix PR needs MERGE_PR_ALLOW_RED=1 from the conductor), re-run"
)


def _git(cwd: Path, *args: str) -> str:
    done = subprocess.run(
        ["git", *GIT_IDENTITY, *args],
        cwd=cwd,
        env={**os.environ, **GIT_ENV},
        check=True,
        capture_output=True,
        text=True,
    )
    return done.stdout.strip()


def _edit_line(repo: Path, path: str, index: int, text: str, message: str) -> None:
    file = repo / path
    lines = file.read_text(encoding="utf-8").splitlines()
    lines[index] = text
    file.write_text("\n".join(lines) + "\n", encoding="utf-8")
    _git(repo, "add", path)
    _git(repo, "commit", "-q", "-m", message)


@unittest.skipUnless(
    shutil.which("jq"), "jq is required: the gh fixture runs merge-pr's --jq"
)
class MergePrTests(unittest.TestCase):
    """Drive the real script on a real origin/clone pair; only `gh` is faked."""

    def setUp(self) -> None:
        self.root = Path(tempfile.mkdtemp(dir="/var/tmp", prefix="merge-pr-test-"))
        self.origin = self.root / "origin.git"
        self.clone = self.root / "clone"
        self.gh_dir = self.root / "gh"
        bin_dir = self.root / "bin"
        self.gh_dir.mkdir()
        bin_dir.mkdir()
        gh = bin_dir / "gh"
        gh.write_text(GH_FIXTURE, encoding="utf-8")
        gh.chmod(0o755)
        self.env = {
            **os.environ,
            **GIT_ENV,
            "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}",
            "FAKE_GH_DIR": str(self.gh_dir),
        }
        self.env.pop("MERGE_PR_ALLOW_RED", None)
        self._build_origin()

    def tearDown(self) -> None:
        shutil.rmtree(self.root)

    def _build_origin(self) -> None:
        seed = self.root / "seed"
        _git(self.root, "init", "-q", "--bare", "-b", "develop", str(self.origin))
        _git(self.root, "init", "-q", "-b", "develop", str(seed))
        (seed / "gc.txt").write_text(
            "".join(f"line {n}\n" for n in range(1, 21)), encoding="utf-8"
        )
        (seed / "other.txt").write_text("base\n", encoding="utf-8")
        _git(seed, "add", "gc.txt", "other.txt")
        _git(seed, "commit", "-q", "-m", "develop: one")
        _git(seed, "push", "-q", str(self.origin), "develop")
        _git(self.root, "clone", "-q", str(self.origin), str(self.clone))
        # PR branches are cut from the base; develop then moves on by one edit to gc.txt.
        _git(self.clone, "switch", "-q", "-c", "disjoint")
        _edit_line(
            self.clone, "other.txt", 0, "disjoint edit", "disjoint: edit other.txt"
        )
        _git(self.clone, "push", "-q", "origin", "disjoint")
        _git(self.clone, "switch", "-q", "develop")
        _git(self.clone, "switch", "-q", "-c", "shared")
        _edit_line(
            self.clone,
            "gc.txt",
            18,
            "line 19 shared edit",
            "shared: edit gc.txt bottom",
        )
        _git(self.clone, "push", "-q", "origin", "shared")
        _git(self.clone, "switch", "-q", "develop")
        _edit_line(
            self.clone, "gc.txt", 0, "line 1 develop edit", "develop: edit gc.txt top"
        )
        _git(self.clone, "push", "-q", "origin", "develop")
        _git(self.clone, "switch", "-q", "-c", "current")
        _edit_line(
            self.clone, "other.txt", 0, "current edit", "current: on top of develop"
        )
        _git(self.clone, "push", "-q", "origin", "current")

    def _write_pr(
        self,
        number: int,
        head: str,
        *,
        draft: bool = False,
        sha: str | None = None,
    ) -> None:
        if sha is None:
            sha = _git(self.clone, "rev-parse", head)
        (self.gh_dir / f"pr-{number}.env").write_text(
            f"state=OPEN\nisDraft={'true' if draft else 'false'}\nbaseRefName=develop\n"
            f"headRefName={head}\nmergeable=MERGEABLE\nreviewDecision=\nheadRefOid={sha}\n",
            encoding="utf-8",
        )

    def _write_runs(self, runs: list[dict[str, str]]) -> None:
        (self.gh_dir / "runs.json").write_text(json.dumps(runs), encoding="utf-8")

    def _merge(
        self, number: int, extra_env: dict[str, str] | None = None
    ) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [str(MERGE_PR), str(number)],
            cwd=self.clone,
            env={**self.env, **(extra_env or {})},
            capture_output=True,
            text=True,
            check=False,
        )

    def _merge_log(self) -> Path:
        return self.gh_dir / "merge.log"

    def _assert_merged(
        self, done: subprocess.CompletedProcess[str], number: int, head: str
    ) -> None:
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        self.assertIn(f"merged {head} into develop", done.stdout)
        self.assertIn(
            f"pr merge {number}", self._merge_log().read_text(encoding="utf-8")
        )

    def _assert_refused(
        self, done: subprocess.CompletedProcess[str], number: int
    ) -> str:
        self.assertEqual(done.returncode, 1, done.stdout + done.stderr)
        lines = done.stdout.splitlines()
        self.assertEqual(len(lines), 1, done.stdout)
        self.assertTrue(lines[0].startswith(f"merge-pr #{number}: refused: "), lines[0])
        self.assertFalse(self._merge_log().exists())
        return lines[0]

    def test_branch_containing_develop_tip_merges(self) -> None:
        self._write_pr(1, "current")
        self._assert_merged(self._merge(1), 1, "current")

    def test_branch_exactly_at_develop_tip_merges(self) -> None:
        _git(self.clone, "branch", "tipped", "origin/develop")
        self._write_pr(4, "tipped")
        self._assert_merged(self._merge(4), 4, "tipped")

    def test_behind_develop_but_disjoint_files_merges(self) -> None:
        self._write_pr(1, "disjoint")
        self._assert_merged(self._merge(1), 1, "disjoint")

    def test_shared_file_in_different_hunks_is_refused(self) -> None:
        self._write_pr(2, "shared")
        line = self._assert_refused(self._merge(2), 2)
        self.assertIn("both changed gc.txt", line)
        self.assertIn("next:", line)
        self.assertIn("merge origin/develop into shared", line)

    def test_shared_file_merges_after_develop_is_merged_in(self) -> None:
        self._write_pr(2, "shared")
        self._assert_refused(self._merge(2), 2)
        _git(self.clone, "switch", "-q", "shared")
        _git(self.clone, "merge", "-q", "--no-edit", "origin/develop")
        _git(self.clone, "push", "-q", "origin", "shared")
        self._write_pr(2, "shared")
        self._assert_merged(self._merge(2), 2, "shared")

    def test_red_develop_refuses_merges(self) -> None:
        self._write_runs(RED_RUNS)
        self._write_pr(1, "disjoint")
        done = self._merge(1)
        self.assertEqual(done.returncode, 1, done.stdout + done.stderr)
        self.assertEqual(done.stdout, f"merge-pr #1: refused: {RED_MESSAGE}\n")
        self.assertFalse(self._merge_log().exists())

    def test_allow_red_env_merges_into_red_develop(self) -> None:
        self._write_runs(RED_RUNS)
        self._write_pr(1, "disjoint")
        self._assert_merged(self._merge(1, {"MERGE_PR_ALLOW_RED": "1"}), 1, "disjoint")

    def test_fix_develop_head_merges_into_red_develop(self) -> None:
        self._write_runs(RED_RUNS)
        _git(self.clone, "branch", "fix-develop-gc", "origin/develop")
        self._write_pr(7, "fix-develop-gc")
        self._assert_merged(self._merge(7), 7, "fix-develop-gc")

    def test_draft_refusal_still_fires_first(self) -> None:
        self._write_runs(RED_RUNS)
        self._write_pr(3, "shared", draft=True)
        done = self._merge(3)
        self.assertEqual(done.returncode, 1, done.stdout + done.stderr)
        self.assertEqual(
            done.stdout,
            "merge-pr #3: refused: draft (the lead marks it ready at its gate)\n",
        )
        self.assertFalse(self._merge_log().exists())

    def test_unfetched_head_sha_is_refused(self) -> None:
        self._write_pr(6, "shared", sha=UNFETCHED_SHA)
        line = self._assert_refused(self._merge(6), 6)
        self.assertIn("was not fetched", line)

    def test_develop_moved_on_origin_is_seen_by_fetch(self) -> None:
        # The clone's origin/develop is still `develop: one + edit to gc.txt`; only the fetch inside
        # merge-pr sees the new `other.txt` edit, which `disjoint` also changed.
        other = self.root / "other"
        _git(self.root, "clone", "-q", str(self.origin), str(other))
        _edit_line(other, "other.txt", 0, "develop three edit", "develop: three")
        _git(other, "push", "-q", "origin", "develop")
        tip = _git(self.origin, "rev-parse", "--short", "develop")
        self.assertNotEqual(
            _git(self.clone, "rev-parse", "--short", "origin/develop"), tip
        )
        self._write_pr(5, "disjoint")
        line = self._assert_refused(self._merge(5), 5)
        self.assertIn("both changed other.txt", line)
        self.assertIn("merge origin/develop into disjoint", line)


if __name__ == "__main__":
    unittest.main()
