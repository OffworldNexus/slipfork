"""Drift guard: every live-gated integration test is listed in the Makefile's `LIVE_SUITES`.

A live-gated target is an integration test under `crates/*/tests` that needs the `live` feature
(a crate-level `#![cfg(...)]` header naming `feature = "live"`, possibly compound such as
`all(feature = "live", unix)`, or a `[[test]] required-features` entry in its crate's
`Cargo.toml`), or whose name ends in `_live`. `LIVE_SUITES` is read through `make
print-live-suites`, so the Makefile stays the one source of truth. Nothing is mocked: real
`make`, real manifests, real test sources.

An opt-out is allowed only with a written reason, one entry per target, in `LIVE_SUITE_OPT_OUT`.

`python tools/tests/test_live_suites.py --check [MAKEFILE]` prints each drift problem with its
`next:` remedy and exits 1 when there is one; the negative test drives it against a fixture.
"""

from __future__ import annotations

import os
import re
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parent.parent
REPO_ROOT = TOOLS_DIR.parent
MAKEFILE = REPO_ROOT / "Makefile"
CRATES = REPO_ROOT / "crates"
THIS_FILE = Path(__file__).resolve()

# `<package>/<test>` -> the written reason it is live-named or feature-gated but may stay out of
# LIVE_SUITES. Empty: every live-gated target runs in the live gate.
LIVE_SUITE_OPT_OUT: dict[str, str] = {
    "slipfork/daemon_skew_live": (
        "name-only match: no `live` feature gate; it runs in plain `cargo test` with real "
        "binaries and no Btrfs, pods or lab root, so the live gate does not need it"
    ),
}

# A crate-level `#![cfg(...)]` header; the body may be compound, e.g. `all(feature = "live", unix)`.
CRATE_CFG_HEADER = re.compile(r"^#!\[cfg\((.*)\)\]\s*$", re.MULTILINE)
LIVE_FEATURE = re.compile(r'feature\s*=\s*"live"')


def live_cfg_gated(text: str) -> bool:
    """True when a crate-level cfg header requires `feature = "live"`.

    A header containing `not(` gates the opposite build (it runs only with the feature off), so
    it does not count. Item-level `#[cfg(...)]` attributes gate part of a file, not the target.
    """
    return any(
        LIVE_FEATURE.search(body) is not None and "not(" not in body
        for body in CRATE_CFG_HEADER.findall(text)
    )


def live_suites(makefile: Path = MAKEFILE) -> set[str]:
    """`<package>/<test>` for every entry the Makefile's `print-live-suites` prints."""
    # A top-level query: under a parent make, inherited `MAKEFLAGS` (print-directory) would add
    # `make[N]: Entering directory` lines to stdout.
    env = {
        name: value
        for name, value in os.environ.items()
        if name not in ("MAKEFLAGS", "MAKELEVEL", "MFLAGS", "MAKEOVERRIDES")
    }
    result = subprocess.run(
        [
            "make",
            "--no-print-directory",
            "-s",
            "-f",
            str(makefile),
            "print-live-suites",
        ],
        cwd=REPO_ROOT,
        capture_output=True,
        text=True,
        check=False,
        env=env,
    )
    if result.returncode != 0:
        raise AssertionError(
            f"make print-live-suites failed ({result.returncode}): {result.stderr.strip()}"
        )
    suites = {line.strip() for line in result.stdout.splitlines() if line.strip()}
    malformed = sorted(suite for suite in suites if suite.count("/") != 1)
    assert not malformed, f"print-live-suites printed non-suite lines: {malformed}"
    return suites


def integration_targets(crates: Path = CRATES) -> dict[str, tuple[Path, str]]:
    """`<package>/<test>` -> (source file, the live-gate reason or ``) for each crate test target."""
    targets: dict[str, tuple[Path, str]] = {}
    for crate in sorted(crates.iterdir()):
        manifest = crate / "Cargo.toml"
        tests = crate / "tests"
        if not (manifest.is_file() and tests.is_dir()):
            continue
        data = tomllib.loads(manifest.read_text(encoding="utf-8"))
        package = data["package"]["name"]
        declared = {
            entry["name"]: entry.get("required-features", [])
            for entry in data.get("test", [])
        }
        found: list[tuple[str, Path]] = [
            (source.stem, source) for source in sorted(tests.glob("*.rs"))
        ]
        for directory in sorted(p for p in tests.iterdir() if p.is_dir()):
            if (directory / "main.rs").is_file():
                found.append((directory.name, directory / "main.rs"))
        for name, source in found:
            targets[f"{package}/{name}"] = (
                source,
                _live_reason(name, source, declared),
            )
    return targets


def _live_reason(name: str, source: Path, declared: dict[str, list[str]]) -> str:
    reasons = []
    if "live" in declared.get(name, []):
        reasons.append('`[[test]] required-features = ["live"]`')
    if name.endswith("_live"):
        reasons.append("name ends in `_live`")
    if live_cfg_gated(source.read_text(encoding="utf-8")):
        reasons.append('`#![cfg(... feature = "live" ...)]`')
    return "; ".join(reasons)


def drift_problems(makefile: Path = MAKEFILE, crates: Path = CRATES) -> list[str]:
    """Each live-gated target missing from LIVE_SUITES (and not opted out), sorted."""
    suites = live_suites(makefile)
    return sorted(
        f"{target} ({reason})"
        for target, (_, reason) in integration_targets(crates).items()
        if reason and target not in suites and target not in LIVE_SUITE_OPT_OUT
    )


def check_main(argv: list[str]) -> int:
    """`--check [MAKEFILE]`: print every drift problem with its `next:` remedy; 1 if any."""
    makefile = Path(argv[0]) if argv else MAKEFILE
    problems = drift_problems(makefile)
    for problem in problems:
        print(
            f"live-suite drift: {problem} is live-gated but missing from LIVE_SUITES; "
            "next: add it to LIVE_SUITES in the Makefile (or opt out with a written reason in "
            "tools/tests/test_live_suites.py)",
            file=sys.stderr,
        )
    return 1 if problems else 0


class LiveSuitesDriftTests(unittest.TestCase):
    def test_every_live_gated_target_is_in_live_suites(self) -> None:
        self.assertEqual(
            drift_problems(),
            [],
            "live-gated test target(s) missing from the Makefile LIVE_SUITES; "
            "next: add them to LIVE_SUITES (or opt out with a reason in "
            "tools/tests/test_live_suites.py)",
        )

    def test_every_live_suite_names_a_real_test_target(self) -> None:
        targets = integration_targets()
        dangling = sorted(suite for suite in live_suites() if suite not in targets)
        self.assertEqual(
            dangling,
            [],
            "LIVE_SUITES entries with no crates/<pkg>/tests target; "
            "next: fix the typo in the Makefile LIVE_SUITES",
        )

    def test_opt_outs_have_a_reason_and_still_apply(self) -> None:
        targets = integration_targets()
        suites = live_suites()
        for target, reason in LIVE_SUITE_OPT_OUT.items():
            self.assertTrue(
                reason.strip(), f"opt-out for {target} has no written reason"
            )
            self.assertIn(target, targets, f"opt-out {target} names no test target")
            self.assertTrue(targets[target][1], f"opt-out {target} is not live-gated")
            self.assertNotIn(
                target, suites, f"opt-out {target} is already in LIVE_SUITES"
            )


class DriftCheckRunsAndFailsClosed(unittest.TestCase):
    """The real check, run as its own process against real files (no mocks)."""

    # A gated suite, found by name: its position in LIVE_SUITES must not matter.
    DROPPED_SUITE = "slipfork/critical_oneoff_live"

    @classmethod
    def _without_suite(cls, text: str, suite: str = DROPPED_SUITE) -> str:
        """The Makefile with exactly one LIVE_SUITES line for `suite` removed, wherever it sits."""
        line = re.compile(rf"^\t{re.escape(suite)}(?: \\)?\n", re.MULTILINE)
        return line.sub("", text, count=1)

    def setUp(self) -> None:
        # Disk-backed scratch, not the RAM-backed default /tmp.
        self._tmp = tempfile.TemporaryDirectory(dir="/var/tmp")
        self.base = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def _run_check(self, makefile: Path) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [sys.executable, str(THIS_FILE), "--check", str(makefile)],
            capture_output=True,
            text=True,
            check=False,
        )

    def test_the_check_passes_on_the_real_makefile(self) -> None:
        result = self._run_check(MAKEFILE)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_dropping_a_gated_suite_fails_the_check_with_a_remedy(self) -> None:
        text = MAKEFILE.read_text(encoding="utf-8")
        dropped = self._without_suite(text)
        self.assertNotEqual(
            dropped,
            text,
            f"fixture: no LIVE_SUITES line names {self.DROPPED_SUITE}",
        )
        self.assertIn(f"\t{self.DROPPED_SUITE}", text, "fixture: the suite is gated")
        self.assertNotIn(f"\t{self.DROPPED_SUITE}", dropped, "fixture: dropped")
        fixture = self.base / "Makefile"
        fixture.write_text(dropped, encoding="utf-8")
        result = self._run_check(fixture)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("slipfork/critical_oneoff_live", result.stderr)
        self.assertIn("next:", result.stderr)
        self.assertIn("add it to LIVE_SUITES", result.stderr)


class LiveCfgDetectorTests(unittest.TestCase):
    def test_plain_and_compound_live_headers_are_gated(self) -> None:
        for header in (
            '#![cfg(feature = "live")]\n',
            '#![cfg(all(feature = "live", unix))]\n',
            '#![cfg(all(unix,feature="live"))]\n',
        ):
            self.assertTrue(live_cfg_gated(header), header)

    def test_negative_or_item_level_forms_are_not_file_gates(self) -> None:
        for text in (
            '#![cfg(not(feature = "live"))]\n',
            "#![cfg(unix)]\n#[test]\nfn f() {}\n",
            '#[cfg(feature = "live")]\nfn only_one_item() {}\n',
        ):
            self.assertFalse(live_cfg_gated(text), text)


if __name__ == "__main__":
    if sys.argv[1:2] == ["--check"]:
        sys.exit(check_main(sys.argv[2:]))
    unittest.main()
