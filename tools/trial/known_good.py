"""Known-good solutions (#448): the preflight's proof that every check can pass (run_batch.py --preflight).

One solution per trial project, in tools/trial/solutions/<name>/: full files that the preflight writes over a fresh
base of its project (and seed). A solution with push commits them and pushes them to the run's origin, which the origin
check reads. The preflight boots the base with the solution and runs the same verify path as a real run; every check of
its jobs must pass before a batch starts. Between them the solutions cover every check kind.
"""

from __future__ import annotations

import hashlib
from dataclasses import dataclass
from pathlib import Path

from trial_projects import FIXTURES, REPO

SOLUTIONS_DIR = REPO / "tools" / "trial" / "solutions"


@dataclass(frozen=True)
class Solution:
    name: str
    project: str
    seed: str | None
    jobs: tuple[str, ...]
    push: bool

    @property
    def root(self) -> Path:
        return SOLUTIONS_DIR / self.name

    def files(self) -> list[str]:
        return sorted(
            path.relative_to(self.root).as_posix()
            for path in self.root.rglob("*")
            if path.is_file()
        )


# notes runs on its crash base: its overlay is the fixed app.py, so the absent check (t03) and the worker, origin and
# file checks (t04, t10) all run on the same base the crash job is about. node and go run on their plain bases.
SOLUTIONS = (
    Solution("notes", "notes", "crash", ("t03", "t04", "t10"), push=True),
    Solution("node", "node", None, ("t15",), push=True),
    Solution("go", "go", None, ("h01",), push=False),
)


def get_solution(name: str) -> Solution | None:
    return next((solution for solution in SOLUTIONS if solution.name == name), None)


def digest() -> str:
    """One hash over what the preflight depends on: the harness's modules, the fixtures and the solutions."""
    paths = [
        *sorted((REPO / "tools" / "trial").glob("*.py")),
        *sorted(path for path in FIXTURES.rglob("*") if path.is_file()),
        *sorted(path for path in SOLUTIONS_DIR.rglob("*") if path.is_file()),
    ]
    hasher = hashlib.sha256()
    for path in paths:
        hasher.update(path.relative_to(REPO).as_posix().encode())
        hasher.update(path.read_bytes())
    return hasher.hexdigest()[:16]
