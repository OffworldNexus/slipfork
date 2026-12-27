#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""The test budget: the few checks one diff needs, and a cap on how big the suites grow.

    tools/test_plan.py plan [--base origin/develop]      what to run before the push, exactly
    tools/test_plan.py check                             refuse a suite count above its cap
    tools/test_plan.py ci-scope --base origin/develop    `live=` and `desktop=` for ci.yml

`plan` reads the committed and uncommitted diff since the merge base. It names the touched crates
and at most `vm_suites_per_diff` live suites; CI proves the rest on the pull request, once.
The rules and the caps live in tools/test_budget.toml.
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
import tomllib
from dataclasses import dataclass
from pathlib import Path

BUDGET_FILE = "tools/test_budget.toml"
HARNESS = (".opencode/**", "AGENTS.md", "TESTING_PLAN.md", "tools/**", ".github/**")
DOCS = ("docs/**", "specs/**", "README.md", "changelog.d/**", "zensical.toml")
# Suites that start from an empty image store: `make live-test` purges the store before each one, and
# `do_vm.py suite --cold-store` does the same on the lab VM. The tutorial journey builds its worlds
# from nothing, so it needs the same empty start as the cold pull suite.
COLD_SUITES = frozenset({"slipfork/critical_status_live", "slipfork/node_modules_live"})


class PlanError(RuntimeError):
    """The diff or the budget file could not be read."""


def run(root: Path, *argv: str) -> str:
    result = subprocess.run(argv, cwd=root, capture_output=True, text=True, check=False)
    if result.returncode != 0:
        raise PlanError(f"{' '.join(argv)} failed: {result.stderr.strip()}")
    return result.stdout


def matches(path: str, globs: list[str] | tuple[str, ...]) -> bool:
    """Whole-path globs: `*` stays inside one directory, `**` crosses them."""
    for glob in globs:
        rx = re.escape(glob).replace(r"\*\*", ".*").replace(r"\*", "[^/]*")
        if re.fullmatch(rx, path):
            return True
    return False


def changed_paths(root: Path, base: str) -> list[str]:
    merge_base = run(root, "git", "merge-base", base, "HEAD").strip()
    tracked = run(root, "git", "diff", "--name-only", merge_base).splitlines()
    untracked = run(
        root, "git", "ls-files", "--others", "--exclude-standard"
    ).splitlines()
    return sorted({*tracked, *untracked})


def live_suites(root: Path) -> list[str]:
    # Under `make check` a nested make also prints "Entering directory" lines, even with -s.
    return run(root, "make", "-s", "--no-print-directory", "print-live-suites").split()


def test_binaries(root: Path) -> int:
    return len(
        [
            *root.glob("crates/*/tests/*.rs"),
            *root.glob("crates/*/tests/*/main.rs"),
        ]
    )


@dataclass(frozen=True)
class Plan:
    """The local checks for one diff, and the live suites left to CI."""

    crates: list[str]
    vm: list[str]
    left_to_ci: list[str]
    docs: bool
    tools: bool

    def lines(self, base: str) -> list[str]:
        out = [
            "# Before the push. Run each line once; CI runs the full suites on the PR."
        ]
        if self.crates:
            packages = " ".join(f"-p {crate}" for crate in self.crates)
            out += [
                "cargo fmt --all -- --check",
                f"cargo clippy -j2 {packages} --all-targets -- -D warnings",
                (
                    "uv run --no-project tools/keep_log.py run "
                    "--log $CARGO_TARGET_DIR/test.log -- "
                    f"cargo test -j2 {packages} --no-fail-fast"
                ),
            ]
        for suite in self.vm:
            package, test = suite.split("/")
            cold = " --cold-store" if suite in COLD_SUITES else ""
            out.append(
                f"tools/do_vm.py suite{cold} -- -p {package} --features {package}/live "
                f"--test {test} -- --test-threads=1"
            )
        if self.tools:
            out.append("make test-tools")
        if self.docs:
            out.append("uv run --no-project tools/check_docs_honesty.py")
        out += [
            "uv run --no-project tools/guard.py",
            f"uv run --no-project tools/critical_guard.py --base {base} --issue <task>",
        ]
        if self.left_to_ci:
            out.append(f"# Left to CI's live job: {', '.join(self.left_to_ci)}")
        return out


def build_plan(paths: list[str], suites: list[str], budget: dict) -> Plan:
    crates: list[str] = []
    direct: list[str] = []  # live suites whose own source changed: always first
    mapped: list[str] = []
    for path in paths:
        parts = path.split("/")
        if parts[0] == "crates" and len(parts) >= 3:
            if parts[1] not in crates:
                crates.append(parts[1])
            if parts[2] == "tests" and len(parts) > 3:
                stem = parts[3].removesuffix(".rs")
                for name in (stem, f"{stem}_live"):
                    if f"{parts[1]}/{name}" in suites:
                        direct.append(f"{parts[1]}/{name}")
                continue
        # A page is no crate, but its rule names the journey that runs it (docs/tutorial/**).
        rule = next((r for r in budget["live"] if matches(path, r["paths"])), None)
        if rule:
            mapped.append(rule["suites"])
    # Round-robin over the rules, so each touched area gets its first suite before any gets a second.
    ranked = [s[i] for i in range(3) for s in mapped if i < len(s)]
    wanted = list(dict.fromkeys([*direct, *ranked]))
    cap = budget["caps"]["vm_suites_per_diff"]
    return Plan(
        crates=crates,
        vm=wanted[:cap],
        left_to_ci=wanted[cap:],
        docs=any(matches(p, DOCS) for p in paths),
        tools=any(matches(p, HARNESS) for p in paths),
    )


def cap_problems(live: int, binaries: int, caps: dict) -> list[str]:
    problems = []
    for name, count in (("live_suites", live), ("test_binaries", binaries)):
        if count > caps[name]:
            problems.append(
                f"{count} {name.replace('_', ' ')}, the cap is {caps[name]}; next: fold the new "
                f"test into an existing journey, or raise `{name}` in {BUDGET_FILE} and say why "
                "in the PR body"
            )
    return problems


def unknown_suites(budget: dict, suites: list[str]) -> list[str]:
    named = {suite for rule in budget["live"] for suite in rule["suites"]}
    return [
        f"{BUDGET_FILE} names {suite}, which is not in LIVE_SUITES; next: fix the rule"
        for suite in sorted(named - set(suites))
    ]


def ci_scope(paths: list[str], ci: dict) -> dict[str, bool]:
    return {
        "live": any(
            matches(p, ci["live"]) and not matches(p, ci["live_except"]) for p in paths
        ),
        "desktop": any(matches(p, ci["desktop"]) for p in paths),
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="tools/test_plan.py", description=__doc__.split("\n\n")[0]
    )
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ("plan", "ci-scope"):
        commands.add_parser(name).add_argument("--base", default="origin/develop")
    commands.add_parser("check")
    args = parser.parse_args(argv)
    try:
        root = Path(run(Path.cwd(), "git", "rev-parse", "--show-toplevel").strip())
        budget = tomllib.loads((root / BUDGET_FILE).read_text(encoding="utf-8"))
        if args.command == "check":
            suites = live_suites(root)
            binaries = test_binaries(root)
            problems = [
                *cap_problems(len(suites), binaries, budget["caps"]),
                *unknown_suites(budget, suites),
            ]
            for problem in problems:
                print(f"test-budget: {problem}", file=sys.stderr)
            if not problems:
                print(
                    f"test-budget: OK ({len(suites)} live suites, {binaries} binaries)"
                )
            return 1 if problems else 0
        paths = changed_paths(root, args.base)
        if args.command == "ci-scope":
            for name, needed in ci_scope(paths, budget["ci"]).items():
                print(f"{name}={'true' if needed else 'false'}")
            return 0
        print("\n".join(build_plan(paths, live_suites(root), budget).lines(args.base)))
        return 0
    except (PlanError, OSError, tomllib.TOMLDecodeError, KeyError) as error:
        print(f"error: {error}\nnext: git fetch origin, then re-run", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
