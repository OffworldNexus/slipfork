#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Assemble `changelog.d/` fragments into the dated `CHANGELOG.md` section of a release.

Feature PRs add one `changelog.d/<issue>-<slug>.md` fragment each instead of editing `CHANGELOG.md`,
so no two PRs conflict on it. The release PR runs this once:

    uv run --no-project tools/changelog_release.py --version 0.3.0 --date 2026-12-10

It keeps the `## [Unreleased]` body (if any) byte-for-byte, merges each heading's fragment bullets
into the last existing `### <Heading>` block of that heading (or appends a new block when there is
none), renames the section to `## [<version>] - <date>`, and deletes the fragments. Every input is
validated before anything is written or deleted. Exit 0 on success, 2 when refused.
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
from dataclasses import dataclass
from datetime import date
from pathlib import Path

CHANGELOG = "CHANGELOG.md"
FRAGMENT_DIR = "changelog.d"
README = "README.md"
HEADINGS = ("Added", "Changed", "Deprecated", "Removed", "Fixed", "Security")
HEADING_LINES = frozenset(f"### {name}" for name in HEADINGS)
UNRELEASED_TITLES = frozenset({"## [Unreleased]", "## Unreleased"})
VERSION_RE = re.compile(r"\d+\.\d+\.\d+")
DATE_RE = re.compile(r"\d{4}-\d{2}-\d{2}")
EXIT_OK = 0
EXIT_REFUSED = 2


class ReleaseRefused(Exception):
    """The inputs cannot be released; the message is one `file: problem; next: remedy` line."""


@dataclass(frozen=True, slots=True)
class Fragment:
    path: Path
    heading: str
    lines: tuple[str, ...]


class ChangelogRelease:
    """Assembles one release into `CHANGELOG.md`: validates every input, then writes and deletes."""

    def __init__(self, root: Path, version: str, release_date: str) -> None:
        self._root = root
        self._version = version
        self._date = release_date

    def assemble(self) -> int:
        """Write the release section, delete its fragments, and return how many were assembled."""
        self._check_arguments()
        changelog = self._root / CHANGELOG
        if not changelog.is_file():
            raise ReleaseRefused(
                f"{CHANGELOG}: not found; next: run from the repository root or pass --root DIR"
            )
        text = self._read_text(changelog, CHANGELOG)
        fragments = self._read_fragments()
        assembled = self._assembled_text(text, fragments)
        changelog.write_bytes(assembled.encode("utf-8"))
        for fragment in fragments:
            fragment.path.unlink()
        return len(fragments)

    def _check_arguments(self) -> None:
        if VERSION_RE.fullmatch(self._version) is None:
            raise ReleaseRefused(
                f"--version {self._version!r}: not MAJOR.MINOR.PATCH; next: pass e.g. --version 0.3.0"
            )
        try:
            date.fromisoformat(self._date)
        except ValueError:
            valid = False
        else:
            valid = DATE_RE.fullmatch(self._date) is not None
        if not valid:
            raise ReleaseRefused(
                f"--date {self._date!r}: not YYYY-MM-DD; next: pass e.g. --date 2026-12-10"
            )

    def _read_fragments(self) -> list[Fragment]:
        folder = self._root / FRAGMENT_DIR
        if not folder.is_dir():
            return []
        paths = sorted(
            path
            for path in folder.glob("*.md")
            if path.is_file() and path.name != README
        )
        return [self._parse_fragment(path) for path in paths]

    def _parse_fragment(self, path: Path) -> Fragment:
        rel = self._rel(path)
        lines = self._read_text(path, rel).splitlines()
        filled = [number for number, line in enumerate(lines) if line.strip()]
        if not filled:
            raise ReleaseRefused(
                f"{rel}: empty fragment; next: start it with a `### <Heading>` line, then `- ` bullets"
            )
        first, last = filled[0], filled[-1]
        heading = lines[first]
        if heading not in HEADING_LINES:
            raise ReleaseRefused(
                f"{rel}: line {first + 1} is {heading!r}, not a `### <Heading>`; "
                "next: use ### Added, ### Changed, ### Deprecated, ### Removed, ### Fixed or ### Security"
            )
        bullets = 0
        for number in range(first + 1, last + 1):
            line = lines[number]
            if not line.strip():
                continue
            if line.startswith("#"):
                raise ReleaseRefused(
                    f"{rel}: line {number + 1} starts a second heading; "
                    "next: one heading per fragment, so put it in another fragment"
                )
            if line.startswith("- "):
                bullets += 1
            elif not line[0].isspace():
                raise ReleaseRefused(
                    f"{rel}: line {number + 1} is not a `- ` bullet; "
                    "next: start it with `- ` or indent it under a bullet"
                )
        if bullets == 0:
            raise ReleaseRefused(
                f"{rel}: no `- ` bullet under {heading}; next: add at least one bullet"
            )
        return Fragment(
            path=path,
            heading=heading.removeprefix("### "),
            lines=tuple(lines[filled[1] : last + 1]),
        )

    def _assembled_text(self, text: str, fragments: list[Fragment]) -> str:
        if any(line.startswith(f"## [{self._version}]") for line in text.splitlines()):
            raise ReleaseRefused(
                f"{CHANGELOG}: ## [{self._version}] already exists; "
                "next: pick the next version or remove the duplicate section"
            )
        lines = text.splitlines(keepends=True)
        start = next(
            (
                i
                for i, line in enumerate(lines)
                if line.rstrip("\r\n") in UNRELEASED_TITLES
            ),
            None,
        )
        if start is None:
            body = ""
            insert_at = next(
                (i for i, line in enumerate(lines) if line.startswith("## [")),
                len(lines),
            )
            before, after = lines[:insert_at], lines[insert_at:]
        else:
            end = next(
                (i for i in range(start + 1, len(lines)) if lines[i].startswith("## ")),
                len(lines),
            )
            body = "".join(lines[start + 1 : end])
            before, after = lines[:start], lines[end:]
        if not body.strip() and not fragments:
            raise ReleaseRefused(
                f"nothing to release; next: add a fragment under {FRAGMENT_DIR}/ "
                f"or lines under ## [Unreleased] in {CHANGELOG}"
            )
        heading = f"## [{self._version}] - {self._date}\n"
        section = self._section_body(body, fragments)
        return "".join(before) + heading + section + "".join(after)

    def _section_body(self, body: str, fragments: list[Fragment]) -> str:
        """Existing lines verbatim; each heading's bullets go after the last bullet of its last
        existing block, and a heading with no existing block gets a new block at the end."""
        lines = body.splitlines(keepends=True)
        inserts: dict[int, list[str]] = {}
        appended: list[str] = []
        for heading in HEADINGS:
            bullets = [
                f"{line}\n"
                for fragment in fragments
                if fragment.heading == heading
                for line in fragment.lines
            ]
            if not bullets:
                continue
            starts = [
                i for i, line in enumerate(lines) if line.rstrip() == f"### {heading}"
            ]
            if not starts:
                appended.append(f"### {heading}\n\n" + "".join(bullets) + "\n")
                continue
            start = starts[-1]
            end = next(
                (j for j in range(start + 1, len(lines)) if lines[j].startswith("#")),
                len(lines),
            )
            filled = [j for j in range(start + 1, end) if lines[j].strip()]
            if filled:
                inserts[filled[-1]] = bullets
            else:
                inserts[start] = ["\n", *bullets]
        merged: list[str] = []
        for number, line in enumerate(lines):
            merged.append(line)
            if number in inserts:
                if not line.endswith("\n"):
                    merged.append("\n")
                merged.extend(inserts[number])
        text = "".join(merged)
        if not appended:
            return text
        return self._separated(text) + "".join(appended)

    @staticmethod
    def _separated(body: str) -> str:
        if not body.strip():
            return "\n"
        if not body.endswith("\n"):
            body += "\n"
        if not body.endswith("\n\n"):
            body += "\n"
        return body

    def _rel(self, path: Path) -> str:
        return path.relative_to(self._root).as_posix()

    @staticmethod
    def _read_text(path: Path, rel: str) -> str:
        try:
            return path.read_bytes().decode("utf-8")
        except UnicodeDecodeError:
            raise ReleaseRefused(
                f"{rel}: not UTF-8 text; next: save it as UTF-8"
            ) from None


def default_root() -> Path:
    """The git repository root, or the current directory outside a repository."""
    result = subprocess.run(
        ["git", "rev-parse", "--show-toplevel"],
        capture_output=True,
        text=True,
        check=False,
    )
    top = result.stdout.strip()
    return Path(top) if result.returncode == 0 and top else Path.cwd()


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Assemble changelog.d/ fragments into CHANGELOG.md for a release."
    )
    parser.add_argument("--version", required=True, help="release version, e.g. 0.3.0")
    parser.add_argument("--date", required=True, help="release date, YYYY-MM-DD")
    parser.add_argument(
        "--root",
        type=Path,
        default=None,
        help="repository root (default: the git root, else the current directory)",
    )
    args = parser.parse_args(argv)
    root = (args.root or default_root()).resolve()
    try:
        count = ChangelogRelease(root, args.version, args.date).assemble()
    except ReleaseRefused as refusal:
        print(f"error: {refusal}", file=sys.stderr)
        return EXIT_REFUSED
    print(f"ok   changelog: {count} fragment(s) assembled into {args.version}")
    return EXIT_OK


if __name__ == "__main__":
    raise SystemExit(main())
