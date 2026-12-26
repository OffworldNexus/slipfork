"""Unit tests for Slipfork harness tools (`guard.py`, `critical_guard.py`, `check_docs_honesty.py`)."""

from __future__ import annotations

import importlib.util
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


def _load_tool(name: str) -> ModuleType:
    path = TOOLS_DIR / f"{name}.py"
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    sys.modules[name] = mod
    spec.loader.exec_module(mod)
    return mod


guard_mod = _load_tool("guard")
crit_mod = _load_tool("critical_guard")
docs_honesty_mod = _load_tool("check_docs_honesty")
site_source_mod = _load_tool("site_source")


def _git_repo(tmp_path: Path) -> Path:
    env = {**os.environ, "GIT_CONFIG_GLOBAL": "/dev/null"}
    subprocess.run(["git", "init", "-b", "develop"], cwd=tmp_path, check=True, env=env)
    subprocess.run(
        ["git", "config", "user.email", "test@example.com"],
        cwd=tmp_path,
        check=True,
        env=env,
    )
    subprocess.run(
        ["git", "config", "user.name", "Test"], cwd=tmp_path, check=True, env=env
    )
    return tmp_path


class ToolsTests(unittest.TestCase):
    """Exercise the stdlib-only harness tools against real on-disk trees."""

    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.tmp_path = Path(self._tmp.name)

    def test_guard_rejects_derived_marker_and_secret_env(self) -> None:
        tmp_path = self.tmp_path
        repo = _git_repo(tmp_path)
        (repo / "docs" / "design").mkdir(parents=True)
        (repo / "docs" / "design" / "spec.md").write_text(
            "Width is 420px [derived] from intuition.\n", encoding="utf-8"
        )
        (repo / ".env").write_text("SECRET=123\n", encoding="utf-8")

        violations, _ = guard_mod.inspect(repo)
        reasons = {v.path: v.reason for v in violations}
        self.assertIn(".env", reasons)
        self.assertIn("docs/design/spec.md", reasons)
        self.assertIn("[derived]", reasons["docs/design/spec.md"])

    def test_guard_rejects_raw_print_outside_the_renderer_allowlist(self) -> None:
        tmp_path = self.tmp_path
        repo = _git_repo(tmp_path)
        open_file = repo / "crates" / "slipfork" / "src" / "commands" / "open.rs"
        open_file.parent.mkdir(parents=True)
        open_file.write_text('fn open() { println!("x"); }\n', encoding="utf-8")

        violations, _ = guard_mod.inspect(repo)
        reasons = {v.path: v.reason for v in violations}
        self.assertIn("crates/slipfork/src/commands/open.rs", reasons)
        self.assertIn("raw print", reasons["crates/slipfork/src/commands/open.rs"])

        open_file.write_text("fn open() {}\n", encoding="utf-8")
        allowlisted = next(
            path
            for path in sorted(guard_mod.RAW_PRINT_ALLOWLIST)
            if path.suffix == ".rs"
        )
        allowlisted_file = repo / allowlisted
        allowlisted_file.parent.mkdir(parents=True, exist_ok=True)
        allowlisted_file.write_text(
            'fn sink() { println!("live"); }\n', encoding="utf-8"
        )
        violations, _ = guard_mod.inspect(repo)
        self.assertEqual(
            [v for v in violations if "raw print" in v.reason],
            [],
            f"a clean file and the allowlisted sink {allowlisted} pass",
        )

    def test_guard_flags_raw_print_in_report_model_and_secret(self) -> None:
        repo = _git_repo(self.tmp_path)
        for relative in (
            "crates/slipfork/src/ui/report/model.rs",
            "crates/slipfork/src/commands/secret.rs",
        ):
            planted = repo / relative
            planted.parent.mkdir(parents=True, exist_ok=True)
            planted.write_text('fn f() { println!("x"); }\n', encoding="utf-8")
            violations, _ = guard_mod.inspect(repo)
            reasons = {v.path: v.reason for v in violations}
            self.assertIn(relative, reasons)
            self.assertIn("raw print", reasons[relative])
            planted.unlink()

    def test_critical_guard_reads_globs_from_the_issue_paths_section(self) -> None:
        body = (
            "## Goal\nShip it.\n\n## Context\n- `crates/elsewhere/src/lib.rs:1` is context only\n\n"
            "## Paths\n`crates/slipfork-world/src/**`, `crates/slipfork-world/tests/**`\n\n"
            "## Acceptance\n- [ ] `cargo test -p slipfork-world`\n"
        )
        self.assertEqual(
            crit_mod.parse_issue_paths(body),
            ["crates/slipfork-world/src/**", "crates/slipfork-world/tests/**"],
        )
        self.assertEqual(crit_mod.parse_issue_paths("## Goal\nno paths here\n"), [])

    def _committed_repo_with(
        self, relative: str, content: str
    ) -> tuple[Path, Path, str]:
        env = {**os.environ, "GIT_CONFIG_GLOBAL": "/dev/null"}
        repo = _git_repo(self.tmp_path)
        tracked = repo / relative
        tracked.parent.mkdir(parents=True)
        tracked.write_text(content, encoding="utf-8")
        subprocess.run(["git", "add", "."], cwd=repo, check=True, env=env)
        subprocess.run(
            ["git", "commit", "--no-gpg-sign", "-m", "init"],
            cwd=repo,
            check=True,
            env=env,
        )
        base = subprocess.run(
            ["git", "rev-parse", "HEAD"],
            cwd=repo,
            check=True,
            capture_output=True,
            text=True,
            env=env,
        ).stdout.strip()
        return repo, tracked, base

    def test_critical_guard_allows_untracked_addition_and_blocks_unauthorized_edit(
        self,
    ) -> None:
        repo, crit_file, base = self._committed_repo_with(
            "crates/slipfork-forkfile/tests/critical_modes.rs", "#[test] fn a() {}\n"
        )
        guard = ["--repo", str(repo), "--base", base, "--paths"]

        # 1. A brand-new untracked critical test is always allowed.
        new_crit = repo / "crates" / "slipfork-dag" / "tests" / "critical_dag.rs"
        new_crit.parent.mkdir(parents=True)
        new_crit.write_text("#[test] fn b() {}\n", encoding="utf-8")
        self.assertEqual(crit_mod.main([*guard, "crates/slipfork-dag/**"]), 0)

        # 2. Editing the existing critical test without a covering path fails.
        crit_file.write_text("#[test] fn weakened() {}\n", encoding="utf-8")
        self.assertEqual(crit_mod.main([*guard, "crates/slipfork-dag/**"]), 1)

        # 3. A covering glob authorizes it; without any scope the guard only reports.
        self.assertEqual(
            crit_mod.main([*guard, "crates/slipfork-forkfile/tests/**"]), 0
        )
        self.assertEqual(crit_mod.main(["--repo", str(repo), "--base", base]), 0)

    def test_critical_guard_protects_opencode_plugin_tests(self) -> None:
        repo, plugin_test, base = self._committed_repo_with(
            "packages/opencode-slipfork/tests/e2e.test.ts", "test('e2e', () => {});\n"
        )
        guard = ["--repo", str(repo), "--base", base, "--paths"]

        # 1. A brand-new untracked plugin suite is always allowed.
        plugin_test.with_name("contract.test.ts").write_text(
            "test('contract', () => {});\n", encoding="utf-8"
        )
        self.assertEqual(
            crit_mod.main([*guard, "packages/opencode-slipfork/src/**"]), 0
        )

        # 2. Editing a tracked plugin suite without a covering path fails.
        plugin_test.write_text("test('e2e weakened', () => {});\n", encoding="utf-8")
        self.assertEqual(
            crit_mod.main([*guard, "packages/opencode-slipfork/src/**"]), 1
        )

        # 3. Authorizing packages/opencode-slipfork/tests/** passes.
        self.assertEqual(
            crit_mod.main([*guard, "packages/opencode-slipfork/tests/**"]), 0
        )

    def test_docs_honesty_rejects_vaporware_subcommands_in_published_docs(self) -> None:
        tmp_path = self.tmp_path
        (tmp_path / "docs" / "design").mkdir(parents=True)
        (tmp_path / "zensical.toml").write_text(
            '[project]\nexclude_docs = """/design/\n"""\n', encoding="utf-8"
        )
        (tmp_path / "docs" / "index.md").write_text(
            "```console\n$ slipfork doctor\n$ slipfork up\n```\n", encoding="utf-8"
        )
        (tmp_path / "docs" / "design" / "target-dx.md").write_text(
            "```console\n$ slipfork up\n$ slipfork test\n```\n", encoding="utf-8"
        )
        help_out = "Usage: slipfork <COMMAND>\n\nCommands:\n  doctor  Probe host\n  fork    Clone world\n"
        valid = docs_honesty_mod.extract_help_subcommands(help_out)
        published = docs_honesty_mod.published_doc_files(tmp_path)
        errs = docs_honesty_mod.find_vaporware_commands(published, valid, tmp_path)
        self.assertEqual(len(errs), 1)
        self.assertIn("slipfork up", errs[0])

    def test_docs_honesty_scans_forkfile_fences_and_requires_nav_pages(self) -> None:
        tmp_path = self.tmp_path
        (tmp_path / "docs").mkdir()
        (tmp_path / "docs" / "index.md").write_text(
            "```forkfile\n# forkfile: 0.1\nimage api . {\n  service web { port 8000 }\n}\n```\n\n"
            "```console\n$ slipfork up\n$ slipfork doctor\n```\n\n"
            '```bash linenums="1"\n$ slipfork prune\n```\n',
            encoding="utf-8",
        )
        (tmp_path / "zensical.toml").write_text(
            '[project]\nnav = [{ "Home" = "index.md" }, { "Install" = "install.md" }]\n',
            encoding="utf-8",
        )
        help_out = "Usage: slipfork <COMMAND>\n\nCommands:\n  up  Boot a world\n  doctor  Probe host\n"
        valid = docs_honesty_mod.extract_help_subcommands(help_out)
        published = docs_honesty_mod.published_doc_files(tmp_path)
        errs = docs_honesty_mod.find_vaporware_commands(published, valid, tmp_path)
        self.assertEqual(len(errs), 1)
        self.assertIn("slipfork prune", errs[0])
        self.assertEqual(docs_honesty_mod.missing_nav_pages(tmp_path), ["install.md"])


class SiteSourceTests(unittest.TestCase):
    """The docs site tree is the highest stable release tag at or above v0.2.0."""

    def test_highest_stable_tag_wins_numerically(self) -> None:
        self.assertEqual(
            site_source_mod.select_site_ref(["v0.2.0", "v0.9.0", "v0.10.0"]),
            "v0.10.0",
        )

    def test_prereleases_and_nightlies_are_skipped(self) -> None:
        tags = [
            "v0.11.0-rc.1",
            "v0.11.0-nightly.20260101",
            "v0.10.0-rc.2",
            "v0.2.0",
        ]
        self.assertEqual(site_source_mod.select_site_ref(tags), "v0.2.0")

    def test_only_pre_site_releases_fall_back_to_develop(self) -> None:
        self.assertEqual(
            site_source_mod.select_site_ref(["v0.1.0", "v0.1.1"]), "develop"
        )

    def test_empty_tag_list_falls_back_to_develop(self) -> None:
        self.assertEqual(site_source_mod.select_site_ref([]), "develop")

    def test_blank_lines_and_surrounding_whitespace_are_ignored(self) -> None:
        self.assertEqual(
            site_source_mod.select_site_ref(["", "  v0.3.0 ", "\n"]), "v0.3.0"
        )


if __name__ == "__main__":
    unittest.main()
