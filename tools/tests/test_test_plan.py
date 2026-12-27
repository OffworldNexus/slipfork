"""The test budget: suite selection, caps, CI scope, and the per-branch lab VM minutes."""

from __future__ import annotations

import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parent.parent
REPO_ROOT = TOOLS_DIR.parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import test_plan
from do_vm.budget import VmBudget
from do_vm.config import HarnessError

BUDGET = tomllib.loads((REPO_ROOT / test_plan.BUDGET_FILE).read_text(encoding="utf-8"))
SUITES = test_plan.live_suites(REPO_ROOT)


def plan(*paths: str) -> test_plan.Plan:
    return test_plan.build_plan(list(paths), SUITES, BUDGET)


class SelectionTests(unittest.TestCase):
    def test_a_changed_live_suite_runs_first_and_the_cap_leaves_the_rest_to_ci(
        self,
    ) -> None:
        got = plan(
            "crates/slipfork-world/src/btrfs/ioctl.rs",
            "crates/slipfork/src/doctor/remedy.rs",
            "crates/slipfork/tests/gc_live.rs",
        )
        self.assertEqual(got.crates, ["slipfork-world", "slipfork"])
        self.assertEqual(
            got.vm,
            [
                "slipfork/gc_live",
                "slipfork-world/critical_btrfs_live",
                "slipfork/doctor_btrfs_live",
            ],
        )
        self.assertEqual(
            got.left_to_ci,
            ["slipfork-world/critical_snapshot_graph", "slipfork/critical_fork_live"],
        )

    def test_a_suite_directory_selects_its_suite(self) -> None:
        for path, suite in (
            ("crates/slipfork/tests/critical_fork/cost.rs", "critical_fork_live"),
            (
                "crates/slipfork/tests/node_modules_live/common.rs",
                "node_modules_live",
            ),
        ):
            self.assertEqual(plan(path).vm, [f"slipfork/{suite}"])

    def test_the_cold_suite_asks_for_a_cold_store(self) -> None:
        lines = plan("crates/slipfork/src/ui/ansi.rs").lines("origin/develop")
        self.assertTrue(any("suite --cold-store -- -p slipfork " in x for x in lines))

    def test_a_tutorial_page_selects_the_journey_that_runs_it(self) -> None:
        got = plan("docs/tutorial/part-3.md")
        self.assertEqual(got.vm, ["slipfork/node_modules_live"])
        self.assertEqual((got.crates, got.docs), ([], True))
        self.assertEqual(
            test_plan.ci_scope(["docs/tutorial/part-3.md"], BUDGET["ci"]),
            {"live": True, "desktop": False},
        )

    def test_docs_and_harness_diffs_need_no_cargo_and_no_vm(self) -> None:
        got = plan("docs/index.md", ".opencode/agents/lead.md")
        self.assertEqual(
            (got.crates, got.vm, got.docs, got.tools), ([], [], True, True)
        )
        self.assertFalse(any("cargo" in line for line in got.lines("origin/develop")))


class BudgetFileTests(unittest.TestCase):
    def test_the_repository_is_within_its_caps_and_every_rule_names_a_real_suite(
        self,
    ) -> None:
        result = subprocess.run(
            [sys.executable, str(TOOLS_DIR / "test_plan.py"), "check"],
            cwd=REPO_ROOT,
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_one_suite_above_the_cap_is_refused_with_a_remedy(self) -> None:
        caps = {"live_suites": 2, "test_binaries": 5}
        self.assertEqual(test_plan.cap_problems(2, 5, caps), [])
        (problem,) = test_plan.cap_problems(3, 5, caps)
        self.assertIn("next: fold the new test into an existing journey", problem)

    def test_ci_scope_skips_live_only_when_no_product_code_changed(self) -> None:
        for path, live, desktop in (
            ("docs/index.md", False, False),
            ("tools/guard.py", False, False),
            ("crates/slipfork-lsp/src/lib.rs", False, True),
            ("crates/slipfork-forkfile/src/lib.rs", True, True),
            ("crates/slipfork/src/main.rs", True, False),
            ("Cargo.lock", True, True),
        ):
            with self.subTest(path=path):
                self.assertEqual(
                    test_plan.ci_scope([path], BUDGET["ci"]),
                    {"live": live, "desktop": desktop},
                )


class VmBudgetTests(unittest.TestCase):
    def test_holds_add_up_and_a_spent_branch_is_refused_before_the_gate(self) -> None:
        with tempfile.TemporaryDirectory(dir="/var/tmp") as scratch:
            now = [1000.0]
            budget = VmBudget(Path(scratch), "42-fork-gc", 45, clock=lambda: now[0])
            budget.check("suite")
            for _ in range(2):
                with budget.charge("suite"):
                    now[0] += 23 * 60
            self.assertEqual(budget.spent_seconds(), 46 * 60)
            with self.assertRaisesRegex(HarnessError, "46 of its 45 lab VM minutes"):
                budget.check("suite")
            # Cleanup stays possible, other branches and develop are unaffected, more can be granted.
            budget.check("reap")
            VmBudget(Path(scratch), "43-other", 45).check("suite")
            VmBudget(Path(scratch), "develop", 0).check("suite")
            VmBudget(Path(scratch), "42-fork-gc", 90).check("suite")


if __name__ == "__main__":
    unittest.main()
