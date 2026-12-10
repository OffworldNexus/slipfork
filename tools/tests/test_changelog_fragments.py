"""Tests for the changelog fragment flow: `changelog_release.py` and the guard's CHANGELOG.md check.

Every case runs on real files in a temporary directory: real `git` repositories with a bare `origin`
remote for the guard, and real `CHANGELOG.md` / `changelog.d/` trees for the release assembly.
"""

from __future__ import annotations

import contextlib
import importlib.util
import io
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from types import ModuleType

TOOLS_DIR = Path(__file__).resolve().parent.parent
GIT_ENV = {
    **os.environ,
    "GIT_CONFIG_GLOBAL": "/dev/null",
    "GIT_AUTHOR_NAME": "Test",
    "GIT_AUTHOR_EMAIL": "test@example.com",
    "GIT_COMMITTER_NAME": "Test",
    "GIT_COMMITTER_EMAIL": "test@example.com",
}
CHANGELOG_WITH_UNRELEASED = (
    "# Changelog\n"
    "\n"
    "## [Unreleased]\n"
    "\n"
    "### Added\n"
    "\n"
    "- existing line\n"
    "\n"
    "## [0.2.0] - 2026-11-29\n"
    "\n"
    "- old\n"
)
CHANGELOG_EDIT_REASON = (
    "edit directly only on release/* branches; "
    "next: add changelog.d/<issue>-<slug>.md instead"
)


def _load_tool(name: str) -> ModuleType:
    path = TOOLS_DIR / f"{name}.py"
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    sys.modules[name] = mod
    spec.loader.exec_module(mod)
    return mod


guard_mod = _load_tool("guard")
release_mod = _load_tool("changelog_release")


def _write(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(text.encode("utf-8"))


def _git(cwd: Path, *args: str) -> None:
    subprocess.run(
        ["git", *args], cwd=cwd, env=GIT_ENV, check=True, capture_output=True, text=True
    )


class ReleaseAssemblyTests(unittest.TestCase):
    """`changelog_release.main` over real CHANGELOG.md and changelog.d/ files."""

    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name)

    def _release(self) -> tuple[int, str, str]:
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = release_mod.main(
                [
                    "--version",
                    "0.3.0",
                    "--date",
                    "2026-12-10",
                    "--root",
                    str(self.root),
                ]
            )
        return code, out.getvalue(), err.getvalue()

    def test_fragments_join_the_unreleased_body_in_heading_order(self) -> None:
        _write(self.root / "CHANGELOG.md", CHANGELOG_WITH_UNRELEASED)
        _write(self.root / "changelog.d" / "README.md", "readme\n")
        _write(
            self.root / "changelog.d" / "280-x.md",
            "### Changed\n\n- changed from 280\n",
        )
        _write(
            self.root / "changelog.d" / "246-x.md",
            "### Added\n\n- added from 246\n- second\n",
        )
        _write(
            self.root / "changelog.d" / "272-y.md", "### Fixed\n\n- fixed from 272\n"
        )

        code, out, err = self._release()

        self.assertEqual((code, err), (0, ""))
        self.assertEqual(out, "ok   changelog: 3 fragment(s) assembled into 0.3.0\n")
        self.assertEqual(
            (self.root / "CHANGELOG.md").read_bytes().decode("utf-8"),
            "# Changelog\n"
            "\n"
            "## [0.3.0] - 2026-12-10\n"
            "\n"
            "### Added\n"
            "\n"
            "- existing line\n"
            "- added from 246\n"
            "- second\n"
            "\n"
            "### Changed\n"
            "\n"
            "- changed from 280\n"
            "\n"
            "### Fixed\n"
            "\n"
            "- fixed from 272\n"
            "\n"
            "## [0.2.0] - 2026-11-29\n"
            "\n"
            "- old\n",
        )
        self.assertFalse((self.root / "changelog.d" / "246-x.md").exists())
        self.assertFalse((self.root / "changelog.d" / "272-y.md").exists())
        self.assertFalse((self.root / "changelog.d" / "280-x.md").exists())
        self.assertTrue((self.root / "changelog.d" / "README.md").is_file())

    def test_bullets_join_the_last_of_several_existing_blocks(self) -> None:
        _write(
            self.root / "CHANGELOG.md",
            "# Changelog\n\n## [Unreleased]\n\n### Fixed\n\n- first fixed\n\n"
            "### Fixed\n\n- second fixed\n\n## [0.2.0] - 2026-11-29\n\n- old\n",
        )
        _write(
            self.root / "changelog.d" / "272-y.md", "### Fixed\n\n- fixed from 272\n"
        )

        code, _out, err = self._release()

        self.assertEqual((code, err), (0, ""))
        self.assertEqual(
            (self.root / "CHANGELOG.md").read_bytes().decode("utf-8"),
            "# Changelog\n\n## [0.3.0] - 2026-12-10\n\n"
            "### Fixed\n\n- first fixed\n\n"
            "### Fixed\n\n- second fixed\n- fixed from 272\n\n"
            "## [0.2.0] - 2026-11-29\n\n- old\n",
        )

    def test_fragments_without_unreleased_insert_a_dated_section(self) -> None:
        _write(
            self.root / "CHANGELOG.md",
            "# Changelog\n\nintro\n\n## [0.2.0] - 2026-11-29\n\n- old\n",
        )
        _write(self.root / "changelog.d" / "280-x.md", "### Fixed\n\n- fix\n")

        code, _out, err = self._release()

        self.assertEqual((code, err), (0, ""))
        self.assertEqual(
            (self.root / "CHANGELOG.md").read_bytes().decode("utf-8"),
            "# Changelog\n\nintro\n\n"
            "## [0.3.0] - 2026-12-10\n\n### Fixed\n\n- fix\n\n"
            "## [0.2.0] - 2026-11-29\n\n- old\n",
        )
        self.assertFalse((self.root / "changelog.d" / "280-x.md").exists())

    def test_malformed_fragment_refuses_and_touches_nothing(self) -> None:
        _write(self.root / "CHANGELOG.md", CHANGELOG_WITH_UNRELEASED)
        _write(self.root / "changelog.d" / "246-ok.md", "### Added\n\n- fine\n")
        _write(self.root / "changelog.d" / "280-bad.md", "### Nope\n\n- x\n")

        code, out, err = self._release()

        self.assertEqual((code, out), (2, ""))
        self.assertEqual(
            err,
            "error: changelog.d/280-bad.md: line 1 is '### Nope', not a `### <Heading>`; "
            "next: use ### Added, ### Changed, ### Deprecated, ### Removed, ### Fixed or ### Security\n",
        )
        self.assertEqual(
            (self.root / "CHANGELOG.md").read_bytes().decode("utf-8"),
            CHANGELOG_WITH_UNRELEASED,
        )
        self.assertTrue((self.root / "changelog.d" / "246-ok.md").is_file())
        self.assertTrue((self.root / "changelog.d" / "280-bad.md").is_file())

    def test_nothing_to_release_is_refused(self) -> None:
        _write(
            self.root / "CHANGELOG.md",
            "# Changelog\n\n## [0.2.0] - 2026-11-29\n\n- old\n",
        )

        code, _out, err = self._release()

        self.assertEqual(code, 2)
        self.assertTrue(err.startswith("error: nothing to release; next: "), err)
        self.assertEqual(err.count("\n"), 1)


class ChangelogGuardTests(unittest.TestCase):
    """`guard.changelog_violations` over real feature branches off a real bare origin."""

    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.tmp_path = Path(self._tmp.name)
        saved = os.environ.pop("GITHUB_HEAD_REF", None)
        if saved is not None:
            self.addCleanup(os.environ.__setitem__, "GITHUB_HEAD_REF", saved)

    def _repo_on(self, branch: str) -> Path:
        """A clone with CHANGELOG.md on develop, pushed to a bare origin, then switched to `branch`."""
        origin = self.tmp_path / "origin.git"
        work = self.tmp_path / "work"
        _git(self.tmp_path, "init", "--bare", "-q", "-b", "develop", str(origin))
        _git(self.tmp_path, "init", "-q", "-b", "develop", str(work))
        _write(work / "CHANGELOG.md", CHANGELOG_WITH_UNRELEASED)
        _git(work, "add", "--", "CHANGELOG.md")
        _git(work, "commit", "-q", "-m", "develop")
        _git(work, "remote", "add", "origin", str(origin))
        _git(work, "push", "-q", "origin", "develop")
        _git(work, "switch", "-q", "-c", branch)
        return work

    def test_direct_changelog_edit_on_a_feature_branch_is_refused(self) -> None:
        work = self._repo_on("280-changelog-fragments")
        _write(work / "CHANGELOG.md", CHANGELOG_WITH_UNRELEASED + "\n- uncommitted\n")

        violations = guard_mod.changelog_violations(work)

        self.assertEqual(
            [(v.path, v.reason) for v in violations],
            [("CHANGELOG.md", CHANGELOG_EDIT_REASON)],
        )

    def test_release_branch_may_edit_changelog(self) -> None:
        work = self._repo_on("release/0.3.0")
        _write(work / "CHANGELOG.md", CHANGELOG_WITH_UNRELEASED + "\n- dated\n")

        self.assertEqual(guard_mod.changelog_violations(work), ())

    def test_numbered_feature_branch_is_checked(self) -> None:
        work = self._repo_on("246-workspace-packages")
        _write(work / "CHANGELOG.md", CHANGELOG_WITH_UNRELEASED + "\n- edit\n")

        violations = guard_mod.changelog_violations(work)

        self.assertEqual(
            [(v.path, v.reason) for v in violations],
            [("CHANGELOG.md", CHANGELOG_EDIT_REASON)],
        )

    def test_main_and_a_detached_head_may_edit_changelog(self) -> None:
        work = self._repo_on("main")
        _write(work / "CHANGELOG.md", CHANGELOG_WITH_UNRELEASED + "\n- main\n")
        self.assertEqual(guard_mod.changelog_violations(work), ())

        _git(work, "switch", "-q", "--detach")
        self.assertEqual(guard_mod.changelog_violations(work), ())

    def test_fragment_only_feature_branch_passes(self) -> None:
        work = self._repo_on("280-changelog-fragments")
        _write(
            work / "changelog.d" / "280-changelog-fragments.md", "### Changed\n\n- x\n"
        )
        _git(work, "add", "--", "changelog.d/280-changelog-fragments.md")
        _git(work, "commit", "-q", "-m", "fragment")

        self.assertEqual(guard_mod.changelog_violations(work), ())

    def test_github_head_ref_overrides_the_checked_out_branch(self) -> None:
        work = self._repo_on("280-x")
        _write(work / "CHANGELOG.md", CHANGELOG_WITH_UNRELEASED + "\n- edit\n")
        os.environ["GITHUB_HEAD_REF"] = "release/0.3.0"
        self.addCleanup(os.environ.pop, "GITHUB_HEAD_REF", None)

        self.assertEqual(guard_mod.changelog_violations(work), ())

    def test_missing_origin_develop_fails_closed_under_ci(self) -> None:
        work = self.tmp_path / "plain"
        _git(self.tmp_path, "init", "-q", "-b", "develop", str(work))
        _write(work / "CHANGELOG.md", CHANGELOG_WITH_UNRELEASED)
        _git(work, "add", "--", "CHANGELOG.md")
        _git(work, "commit", "-q", "-m", "develop")
        _git(work, "switch", "-q", "-c", "280-x")
        os.environ["GITHUB_HEAD_REF"] = "280-x"
        self.addCleanup(os.environ.pop, "GITHUB_HEAD_REF", None)

        violations = guard_mod.changelog_violations(work)

        self.assertEqual(
            [(v.path, v.reason) for v in violations],
            [
                (
                    "CHANGELOG.md",
                    "cannot check: origin/develop missing; next: git fetch origin develop",
                )
            ],
        )

    def test_check_is_skipped_without_origin_develop(self) -> None:
        work = self.tmp_path / "plain"
        _git(self.tmp_path, "init", "-q", "-b", "develop", str(work))
        _write(work / "CHANGELOG.md", CHANGELOG_WITH_UNRELEASED)
        _git(work, "add", "--", "CHANGELOG.md")
        _git(work, "commit", "-q", "-m", "develop")
        _git(work, "switch", "-q", "-c", "280-x")
        _write(work / "CHANGELOG.md", CHANGELOG_WITH_UNRELEASED + "\n- edit\n")

        self.assertEqual(guard_mod.changelog_violations(work), ())


if __name__ == "__main__":
    unittest.main()
