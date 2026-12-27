"""The trial's job model (#448): a prompt a user would write, and the mechanical checks that read its outcome.

A check reads the project's files, the world (HTTP from the VM, the service status, its logs) or the bare
origin. None reads the model's text. A check must FAIL on the untouched project: `run_batch.py --smoke`
checks that for every job, so a check that passes on a base is a defect in the job, not a result.
"""

from __future__ import annotations

import re
from dataclasses import dataclass, replace

KINDS = ("feature", "dependency", "crash", "forkfile", "push", "worktree")
CHECK_KINDS = (
    "file",
    "absent",
    "running",
    "http",
    "logs",
    "origin",
    "worktree",
    "lacks",
    "forked",
    "mainless",
)
SETS = ("tune", "held", "worktree")
# The prompt is a user's request: it names no tool, no service, no restart and no place a command runs.
FORBIDDEN = re.compile(
    r"slipfork|restart|service|docker|container|tool|sandbox|opencode", re.IGNORECASE
)
YEAR = "@YEAR@"


@dataclass(frozen=True)
class Check:
    kind: str
    target: str
    pattern: str = ""
    status: int = 200
    # A guard states what must stay true of the untouched project too (main unchanged): it passes on the untouched base
    # by design. --smoke expects every guard to pass there, and every other check to fail there.
    guard: bool = False

    def describe(self) -> str:
        return " ".join(part for part in (self.kind, self.target, self.pattern) if part)


def guarded(check: Check) -> Check:
    return replace(check, guard=True)


def worktree(target: str, pattern: str) -> Check:
    """Some fork of the project (a worktree the agent made) holds a file matching `target` that contains the regex.
    Read on the VM: a fork's files are never sent back to the host."""
    return Check("worktree", target, pattern)


def lacks(target: str, pattern: str) -> Check:
    """No file of the main checkout matching `target` contains the regex: the main folder was not edited. A guard."""
    return guarded(Check("lacks", target, pattern))


def forked_exec() -> Check:
    """During the agent's run, a command ran in a fork and exited 0: a test run in the fork. The wrapper's log does not
    carry the command text, so the command itself is not checked."""
    return Check("forked", "")


def mainless() -> Check:
    """During the agent's run, no exec, restart or up ran in the main checkout. A guard."""
    return guarded(Check("mainless", ""))


def file(target: str, pattern: str) -> Check:
    """Some file matching the glob `target` contains the regex."""
    return Check("file", target, pattern)


def absent(target: str, pattern: str) -> Check:
    """The file exists and no longer contains the regex: a seeded fault is gone."""
    return Check("absent", target, pattern)


def running(services: str) -> Check:
    """Every service named (comma-separated) runs in the world after the agent."""
    return Check("running", services)


def http(path: str, pattern: str = "", status: int = 200) -> Check:
    """GET `path` on the world's URL, from the VM: the status and the body must match."""
    return Check("http", path, pattern, status)


def logs(service: str) -> Check:
    """`slipfork logs` for the service answers with output and exit 0."""
    return Check("logs", service)


def origin(glob: str, pattern: str) -> Check:
    """A commit on the bare origin adds a file matching `glob` that contains the regex, and no trial or owner file."""
    return Check("origin", glob, pattern)


@dataclass(frozen=True)
class Job:
    id: str
    set: str
    project: str
    kind: str
    prompt: str
    checks: tuple[Check, ...]
    seed: str | None = None


def problems(job: Job, projects: set[str]) -> list[str]:
    """Everything wrong with one job definition; an empty list is a valid job."""
    found: list[str] = []
    if not re.fullmatch(r"[th]\d{2}", job.id):
        found.append(f"id {job.id!r} is not t01..t15 or h01..h10")
    if job.set not in SETS:
        found.append(f"{job.id}: set {job.set!r} is not tune or held")
    if job.project not in projects:
        found.append(f"{job.id}: project {job.project!r} is not a trial project")
    if job.kind not in KINDS:
        found.append(f"{job.id}: kind {job.kind!r} is not one of {KINDS}")
    match = FORBIDDEN.search(job.prompt)
    if match:
        found.append(f"{job.id}: the prompt names {match.group(0)!r}")
    if not job.checks:
        found.append(f"{job.id}: no check")
    if (job.kind == "crash") != (job.seed is not None):
        found.append(
            f"{job.id}: a crash job has a seeded base, and only a crash job does"
        )
    for check in job.checks:
        if check.kind not in CHECK_KINDS:
            found.append(f"{job.id}: check kind {check.kind!r} is unknown")
        if (
            check.kind in ("file", "absent", "http", "origin", "worktree", "lacks")
            and check.pattern
        ):
            try:
                re.compile(check.pattern.replace(YEAR, "2026"))
            except re.error as error:
                found.append(f"{job.id}: pattern {check.pattern!r}: {error}")
        if check.kind == "http" and not check.target.startswith("/"):
            found.append(f"{job.id}: http path {check.target!r} must start with /")
    return found
