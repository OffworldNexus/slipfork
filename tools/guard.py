#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Repository hygiene & anti-hallucination guard for Slipfork.

Inspects tracked + staged + untracked non-ignored files and refuses:
1. Any `.env` or `.env.*` secret file (only `.env.example` allowed).
2. Any file > 5 MiB or compiled archive/binary artefact outside `tests/golden/`.
3. Any `[derived]`, `[guessed]`, or `[hallucinated]` marker inside `specs/` or `docs/`
   (learned from an unrelated external audit: missing external facts must halt in `HUMAN.md`,
   never be invented!).
4. Any `println!`/`eprintln!`/`print!`/`eprint!` in `crates/slipfork/src/**/*.rs` outside the
   documented renderer/journal allowlist: user-facing output must flow through `ui::report`.
5. Any edit to `CHANGELOG.md` on a feature branch off `origin/develop`: the change belongs in a
   `changelog.d/<issue>-<slug>.md` fragment (`release/*` branches may edit it).

The guard never assumes `docs/` still exists: the clean-sheet tree carries `specs/` first.
"""

from __future__ import annotations

import os
import re
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path, PurePosixPath

MAX_FILE_BYTES = 5 * 1024 * 1024
GOLDEN_MAX_FILE_BYTES = 1024 * 1024

BANNED_EXTENSIONS = (
    ".whl",
    ".tar",
    ".tar.gz",
    ".tgz",
    ".zip",
    ".so",
    ".dylib",
    ".dll",
    ".pyc",
)
GOLDEN_FOLDER = ("tests", "golden")
ALLOWED_ENV_FILES = frozenset({".env.example"})
SPEC_GUESS_RE = re.compile(r"\[(?:derived|guessed|hallucinated)\]", re.IGNORECASE)
SPEC_ROOTS = frozenset({"specs", "docs"})

# A feature PR adds changelog.d/<issue>-<slug>.md; only release/* branches edit CHANGELOG.md.
CHANGELOG_PATH = "CHANGELOG.md"
DEVELOP_REF = "origin/develop"
# transition (#280): remove once the open PRs of #246, #272 and #278 have merged
TRANSITION_BRANCH_PREFIXES = ("246-", "272-", "278-")

# One `print`-family macro invocation; lexical only, no `#[cfg(test)]` exemption.
RAW_PRINT_RE = re.compile(r"\b(?:println|eprintln|print|eprint)!\s*\(")
RAW_PRINT_SCOPE = ("crates", "slipfork", "src")

# The finite allowlist, one justification each; never widen it to make a branch pass.
RAW_PRINT_ALLOWLIST = {
    PurePosixPath(
        "crates/slipfork/src/ui/report/render.rs"
    ): "the one Report renderer writes section bytes",
    PurePosixPath(
        "crates/slipfork/src/ui/report/exit.rs"
    ): "the stderr block for an unwritable stdout",
    PurePosixPath(
        "crates/slipfork/src/daemon"
    ): "detached daemon journal has no terminal renderer",
    PurePosixPath(
        "crates/slipfork/src/world/supervise.rs"
    ): "supervisor journal survives a dead client",
}

EXIT_OK = 0
EXIT_VIOLATIONS = 1
EXIT_GUARD_FAILED = 2


class GuardError(RuntimeError):
    """The guard could not inspect the repository."""


@dataclass(frozen=True, slots=True)
class Violation:
    path: str
    reason: str


def _mib(size: int) -> str:
    return f"{size / (1024 * 1024):.1f} MiB"


def _git(root: Path, *args: str) -> str:
    result = subprocess.run(
        ["git", *args],
        cwd=root,
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        msg = f"git {' '.join(args)} failed in {root}: {result.stderr.strip()}"
        raise GuardError(msg)
    return result.stdout


def repository_root(start: Path) -> Path:
    return Path(_git(start, "rev-parse", "--show-toplevel").strip())


def candidate_paths(root: Path) -> tuple[PurePosixPath, ...]:
    seen: set[str] = set()
    paths: list[PurePosixPath] = []
    for raw in _git(root, "ls-files", "-z").split("\0"):
        if raw and raw not in seen:
            seen.add(raw)
            paths.append(PurePosixPath(raw))
    status = _git(
        root, "status", "--porcelain=v1", "-z", "--untracked-files=all", "--no-renames"
    )
    for record in status.split("\0"):
        if len(record) < 4:
            continue
        idx, wt, raw = record[0], record[1], record[3:]
        if (idx in "AMRC" or (idx == "?" and wt == "?")) and raw not in seen:
            seen.add(raw)
            paths.append(PurePosixPath(raw))
    return tuple(paths)


def is_secret_env(path: PurePosixPath) -> bool:
    name = path.name
    if name in ALLOWED_ENV_FILES:
        return False
    return name == ".env" or name.startswith(".env.")


def in_golden_folder(path: PurePosixPath) -> bool:
    parts = path.parts
    return any(parts[idx : idx + 2] == GOLDEN_FOLDER for idx in range(len(parts) - 1))


def banned_extension(path: PurePosixPath) -> str | None:
    lower = path.name.lower()
    for ext in BANNED_EXTENSIONS:
        if lower.endswith(ext):
            return ext
    return None


def _is_spec_markdown(path: PurePosixPath) -> bool:
    return (
        bool(path.parts)
        and path.parts[0] in SPEC_ROOTS
        and path.suffix.lower() == ".md"
    )


def _in_raw_print_scope(path: PurePosixPath) -> bool:
    return (
        path.parts[: len(RAW_PRINT_SCOPE)] == RAW_PRINT_SCOPE and path.suffix == ".rs"
    )


def _raw_print_allowed(path: PurePosixPath) -> bool:
    return any(
        path == prefix or prefix in path.parents for prefix in RAW_PRINT_ALLOWLIST
    )


def check_file(
    root: Path, path: PurePosixPath, size: int | None
) -> tuple[Violation, ...]:
    violations: list[Violation] = []
    if is_secret_env(path):
        violations.append(
            Violation(
                str(path),
                "secret file: commit .env.example or a Forkfile instead",
            )
        )
    ext = banned_extension(path)
    if ext is not None:
        if not in_golden_folder(path):
            violations.append(
                Violation(
                    str(path),
                    f"'{ext}' artefact does not belong in git (allowed only in tests/golden/)",
                )
            )
        elif size is not None and size > GOLDEN_MAX_FILE_BYTES:
            violations.append(
                Violation(
                    str(path),
                    f"{_mib(size)} golden file exceeds {_mib(GOLDEN_MAX_FILE_BYTES)} limit",
                )
            )
    if size is not None and size > MAX_FILE_BYTES:
        violations.append(
            Violation(
                str(path), f"{_mib(size)} exceeds {_mib(MAX_FILE_BYTES)} hard limit"
            )
        )
    if _is_spec_markdown(path) and (root / path).is_file():
        text = (root / path).read_text(encoding="utf-8", errors="replace")
        match = SPEC_GUESS_RE.search(text)
        if match is not None:
            violations.append(
                Violation(
                    str(path),
                    f"forbidden {match.group(0)!r} guess marker in specs — block in HUMAN.md instead of inventing specs",
                )
            )
    if (
        _in_raw_print_scope(path)
        and not _raw_print_allowed(path)
        and (root / path).is_file()
    ):
        text = (root / path).read_text(encoding="utf-8", errors="replace")
        for number, line in enumerate(text.splitlines(), start=1):
            if RAW_PRINT_RE.search(line):
                violations.append(
                    Violation(
                        str(path),
                        f"raw print at line {number}: route CLI output through ui::report",
                    )
                )
                break
    return tuple(violations)


def _ref_resolves(root: Path, ref: str) -> bool:
    result = subprocess.run(
        ["git", "rev-parse", "--verify", "--quiet", ref],
        cwd=root,
        capture_output=True,
        text=True,
        check=False,
    )
    return result.returncode == 0


def _changelog_checked(branch: str) -> bool:
    """False for branches that may edit CHANGELOG.md: release, develop, main, detached, transition."""
    return branch not in {"HEAD", "develop", "main"} and not branch.startswith(
        ("release/", *TRANSITION_BRANCH_PREFIXES)
    )


def changelog_violations(root: Path) -> tuple[Violation, ...]:
    """Refuse a CHANGELOG.md edit on a feature branch; fragments are the only route there.

    Without origin/develop the diff base is unknown: under CI (GITHUB_HEAD_REF set) a checked
    feature branch fails closed, while a local checkout skips quietly.
    """
    head_ref = os.environ.get("GITHUB_HEAD_REF") or ""
    if not _ref_resolves(root, DEVELOP_REF):
        if head_ref and _changelog_checked(head_ref):
            return (
                Violation(
                    CHANGELOG_PATH,
                    "cannot check: origin/develop missing; next: git fetch origin develop",
                ),
            )
        return ()
    branch = head_ref or _git(root, "rev-parse", "--abbrev-ref", "HEAD").strip()
    if not _changelog_checked(branch):
        return ()
    base = _git(root, "merge-base", DEVELOP_REF, "HEAD").strip()
    if CHANGELOG_PATH not in _git(root, "diff", "--name-only", base).splitlines():
        return ()
    return (
        Violation(
            CHANGELOG_PATH,
            "edit directly only on release/* branches; "
            "next: add changelog.d/<issue>-<slug>.md instead",
        ),
    )


def _file_size(root: Path, path: PurePosixPath) -> int | None:
    absolute = root / path
    try:
        return absolute.stat().st_size if absolute.is_file() else None
    except OSError:
        return None


def inspect(root: Path) -> tuple[tuple[Violation, ...], int]:
    paths = candidate_paths(root)
    violations: list[Violation] = list(changelog_violations(root))
    for path in paths:
        if not (root / path).exists():
            continue
        violations.extend(check_file(root, path, _file_size(root, path)))
    return tuple(violations), len(paths)


def main() -> int:
    try:
        root = repository_root(Path.cwd())
        violations, checked = inspect(root)
    except GuardError as error:
        print(f"guard: cannot inspect repository: {error}", file=sys.stderr)
        return EXIT_GUARD_FAILED
    if violations:
        lines = [f"guard: {len(violations)} violation(s):"]
        lines.extend(f"  X {v.path}: {v.reason}" for v in violations)
        print("\n".join(lines), file=sys.stderr)
        return EXIT_VIOLATIONS
    print(f"guard: OK ({checked} file(s) checked)")
    return EXIT_OK


if __name__ == "__main__":
    raise SystemExit(main())
