"""The lab VM budget: how many gate minutes one branch may spend on live suites.

Every gated command adds its hold time (never its wait) to one ledger file per branch. Once a branch
has spent its budget, `suite` and `run-synced` are refused before they queue for the gate: CI's
`live` job runs every live suite on the pull request anyway. `develop` and a detached HEAD (the
milestone gate, the curator) are not limited. `cli.py` reads the environment and passes values in.
"""

from __future__ import annotations

import time
from collections.abc import Callable, Iterator
from contextlib import contextmanager
from dataclasses import dataclass
from pathlib import Path

from do_vm.config import HarnessError

DEFAULT_BUDGET_DIR = Path("/var/tmp/slipfork-vm-budget")
DEFAULT_BUDGET_MINUTES = 45
LIMITED_COMMANDS = frozenset({"suite", "run-synced"})
UNLIMITED_BRANCHES = frozenset({"HEAD", "develop"})


@dataclass(frozen=True)
class VmBudget:
    """One branch's ledger: a line `<epoch> <seconds> <command>` per gate hold."""

    directory: Path
    branch: str
    minutes: int
    clock: Callable[[], float] = time.time

    @property
    def ledger(self) -> Path:
        return self.directory / self.branch.replace("/", "_")

    def spent_seconds(self) -> float:
        try:
            lines = self.ledger.read_text(encoding="utf-8").splitlines()
        except FileNotFoundError:
            return 0.0
        return sum(float(line.split(" ")[1]) for line in lines if line.count(" ") >= 2)

    def check(self, command: str) -> None:
        if command not in LIMITED_COMMANDS or self.branch in UNLIMITED_BRANCHES:
            return
        spent = self.spent_seconds() / 60
        if spent >= self.minutes:
            raise HarnessError(
                f"branch {self.branch} has used {spent:.0f} of its {self.minutes} lab VM minutes\n"
                "next: push and let CI's `live` job prove the rest; if the branch really needs the "
                "VM, report BLOCKER: vm-budget (the conductor grants more with "
                "SLIPFORK_VM_BUDGET_MINUTES)"
            )

    @contextmanager
    def charge(self, command: str) -> Iterator[None]:
        started = self.clock()
        try:
            yield
        finally:
            line = f"{int(started)} {self.clock() - started:.0f} {command}\n"
            self.directory.mkdir(parents=True, exist_ok=True)
            with self.ledger.open("a", encoding="utf-8") as ledger:
                ledger.write(line)
