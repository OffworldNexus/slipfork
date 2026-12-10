#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Keep the full log of a test run, and name the tightest pid cap when a run fails.

    uv run --no-project tools/keep_log.py run --log <file> [--label X] [--no-retry] -- <cmd...>
    uv run --no-project tools/keep_log.py pids

`run` executes the command, streams every line live to the console and appends it, unfiltered,
to the log under an `==== attempt N: <argv> ====` separator. A non-zero exit prints the log path,
the `pids:` line (the tightest finite pid cap above this run) and the failing attempt's
`Caused by:` lines.

A host-resource failure is not a test failure. Its signature (`(never executed)`,
`Resource temporarily unavailable (os error 11)`, `failed to spawn work thread`,
`failed to create helper thread`) counts only on a cargo or rustc diagnostic line (`Caused by:`,
`error:`, `error[`, `failed to`, or the cause line right after a bare `Caused by:`), never inside
test output. The command runs once more; a second host-resource failure is reported as one, never
as a flaky test.

`pids` prints the same `pids:` line, or nothing when no finite pid cap binds.

Without `--log` the file is `$KEEP_LOG_DIR/slipfork-<label>.log`, or `/var/tmp` (never RAM `/tmp`).
"""

from __future__ import annotations

import argparse
import os
import shlex
import subprocess
import sys
from collections.abc import Iterable, Iterator, Mapping
from dataclasses import dataclass, field
from pathlib import Path
from typing import TextIO

# What a host out of pids (EAGAIN from posix_spawn or clone) leaves in cargo's and rustc's output.
HOST_RESOURCE_SIGNATURES = (
    "(never executed)",
    "Resource temporarily unavailable",
    "os error 11",
    "failed to spawn work thread",
    "failed to create helper thread",
)
# Only these line starts are cargo/rustc diagnostics; a panic or assertion never starts with one.
DIAGNOSTIC_PREFIXES = ("Caused by:", "error:", "error[", "failed to")
CAUSE_LIMIT = 10
DEFAULT_LOG_DIR = "/var/tmp"
CGROUP_ROOT = Path("/sys/fs/cgroup")
PROC_CGROUP = Path("/proc/self/cgroup")
USAGE = (
    "usage: keep_log.py run --log <file> [--label X] [--no-retry] -- <cmd...>\n"
    "       keep_log.py pids"
)


def default_log_dir(environ: Mapping[str, str] | None = None) -> Path:
    """`$KEEP_LOG_DIR`, else `/var/tmp`: never the RAM-backed `/tmp`."""
    env = os.environ if environ is None else environ
    return Path(env.get("KEEP_LOG_DIR") or DEFAULT_LOG_DIR)


def append_log(log: Path, header: str, lines: Iterable[str]) -> None:
    """Append `header`, then every line unfiltered, to `log`. The one log writer both runners use."""
    log.parent.mkdir(parents=True, exist_ok=True)
    with log.open("a", encoding="utf-8", errors="replace") as handle:
        handle.write(header)
        handle.writelines(lines)


def _read(path: Path) -> str | None:
    try:
        return path.read_text(encoding="utf-8")
    except OSError:
        return None


def _count(text: str | None) -> int | None:
    """A cgroup counter file holds one decimal number, or `max` for no limit."""
    if text is None or not text.strip().isdigit():
        return None
    return int(text.strip())


def _events_max(text: str | None) -> int:
    """The `max` line of `pids.events`: how many forks this cgroup refused at its limit."""
    for line in (text or "").splitlines():
        key, _, value = line.partition(" ")
        if key == "max" and value.strip().isdigit():
            return int(value)
    return 0


@dataclass(frozen=True)
class PidLimit:
    """One cgroup that carries a finite `pids.max`."""

    name: str
    current: int
    maximum: int
    events_max: int

    @property
    def headroom(self) -> int:
        return self.maximum - self.current

    def render(self) -> str:
        line = (
            f"pids: {self.name} pids.current={self.current}/{self.maximum} "
            f"pids.events max={self.events_max} (tightest pid cap above this run)"
        )
        return line + " <-- limit was hit" if self.events_max else line


def _limit_of(directory: Path) -> PidLimit | None:
    maximum = _count(_read(directory / "pids.max"))
    current = _count(_read(directory / "pids.current"))
    if maximum is None or current is None:
        return None
    events = _events_max(_read(directory / "pids.events"))
    return PidLimit(directory.name or "/", current, maximum, events)


class PidFacts:
    """The tightest finite `pids.max` on this process's cgroup path, ancestors included.

    A cap binds at any ancestor, so a per-command scope without a `pids.max` file is judged by
    the slice above it. Both paths are injectable so tests read a real temporary tree.
    """

    def __init__(
        self, cgroup_root: Path = CGROUP_ROOT, proc_cgroup: Path = PROC_CGROUP
    ) -> None:
        self.cgroup_root = cgroup_root
        self.proc_cgroup = proc_cgroup

    def _own_path(self) -> str | None:
        """The cgroup v2 `0::/path` line; None on v1 or when unreadable."""
        for line in (_read(self.proc_cgroup) or "").splitlines():
            parts = line.split(":", 2)
            if len(parts) == 3 and parts[0] == "0" and parts[1] == "":
                return parts[2]
        return None

    def _ancestors(self) -> list[Path]:
        """Existing cgroup directories from this process's own up to the root (a vanished scope is skipped)."""
        own = self._own_path()
        if own is None:
            return []
        names = [part for part in own.split("/") if part]
        found: list[Path] = []
        for depth in range(len(names), -1, -1):
            directory = self.cgroup_root.joinpath(*names[:depth])
            if directory.is_dir():
                found.append(directory)
        return found

    def limit(self) -> PidLimit | None:
        limits = [
            limit
            for directory in self._ancestors()
            if (limit := _limit_of(directory)) is not None
        ]
        return min(limits, key=lambda limit: limit.headroom) if limits else None

    def line(self) -> str | None:
        limit = self.limit()
        return limit.render() if limit is not None else None


@dataclass
class Attempt:
    """One run of the command: its exit code, whether the host ran out, and its `Caused by:` lines."""

    number: int
    exit_code: int = 0
    host_resource: bool = False
    causes: list[str] = field(default_factory=list)
    _cause_follows: bool = False

    def observe(self, line: str) -> None:
        text = line.rstrip("\n")
        stripped = text.strip()
        follows = self._cause_follows
        self._cause_follows = False
        # A signature inside a panic or assertion is test output, never a host failure.
        diagnostic = follows or stripped.startswith(DIAGNOSTIC_PREFIXES)
        if diagnostic and any(
            signature in text for signature in HOST_RESOURCE_SIGNATURES
        ):
            self.host_resource = True
        if len(self.causes) >= CAUSE_LIMIT:
            return
        if follows and stripped:
            self.causes.append(stripped)
        elif stripped.startswith("Caused by:"):
            self.causes.append(stripped)
            self._cause_follows = stripped == "Caused by:"


class LoggedRun:
    """Run one command, keep its full output in `log`, and judge a failure (see the module doc)."""

    def __init__(
        self,
        log: Path,
        *,
        retry: bool = True,
        pids: PidFacts | None = None,
        console: TextIO | None = None,
        err: TextIO | None = None,
    ) -> None:
        self.log = log
        self.retry = retry
        self.pids = pids if pids is not None else PidFacts()
        self.console = console if console is not None else sys.stdout
        self.err = err if err is not None else sys.stderr

    def run(self, argv: list[str]) -> int:
        attempts = 2 if self.retry else 1
        attempt = Attempt(0)
        for number in range(1, attempts + 1):
            attempt = self._attempt(number, argv)
            if attempt.exit_code == 0:
                if number > 1:
                    self._say(
                        f"keep_log: passed on attempt {number}, after a host-resource "
                        f"failure on attempt {number - 1}; full log: {self.log}"
                    )
                return 0
            if not attempt.host_resource:
                self._footer(
                    f"keep_log: FAILED (exit {attempt.exit_code}); full log: {self.log}",
                    attempt,
                )
                return attempt.exit_code
            if number < attempts:
                self._say(
                    "keep_log: host-resource failure (EAGAIN/pids), not a test failure; "
                    "retrying once"
                )
        runs = "1 attempt" if attempts == 1 else f"{attempts} attempts"
        self._footer(
            f"keep_log: host-resource failure (EAGAIN/pids) after {runs}: not a test "
            f"failure, not a flake; full log: {self.log}",
            attempt,
        )
        return attempt.exit_code

    def _attempt(self, number: int, argv: list[str]) -> Attempt:
        attempt = Attempt(number)
        header = f"==== attempt {number}: {shlex.join(argv)} ====\n"
        try:
            process = subprocess.Popen(
                argv,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                text=True,
                errors="replace",
                bufsize=1,
            )
        except OSError as error:
            message = (
                f"keep_log: cannot run {argv[0]}: {error.strerror or error}; "
                "next: check the command name and PATH"
            )
            append_log(self.log, header, [message + "\n"])
            self._say(message)
            attempt.exit_code = 127
            return attempt
        pipe = process.stdout
        assert pipe is not None
        try:
            append_log(self.log, header, self._stream(pipe, attempt))
            attempt.exit_code = process.wait()
        except BaseException:
            process.kill()
            process.wait()
            raise
        finally:
            pipe.close()
        return attempt

    def _stream(self, pipe: TextIO, attempt: Attempt) -> Iterator[str]:
        """Echo each child line live, judge it, and hand it to the log writer unfiltered."""
        for line in pipe:
            self.console.write(line)
            self.console.flush()
            attempt.observe(line)
            yield line

    def _footer(self, headline: str, attempt: Attempt) -> None:
        self._say(headline)
        pids = self.pids.line()
        if pids is not None:
            self._say(pids)
        for cause in attempt.causes:
            self._say(f"keep_log: {cause}")

    def _say(self, message: str) -> None:
        print(message, file=self.err, flush=True)


def _run(args: list[str]) -> int:
    if "--" not in args:
        print(
            "keep_log: no `--` before the command; next: keep_log.py run --log <file> -- <cmd...>",
            file=sys.stderr,
        )
        return 2
    cut = args.index("--")
    parser = argparse.ArgumentParser(prog="keep_log.py run")
    parser.add_argument("--log", type=Path, help="log file to append to")
    parser.add_argument(
        "--label", default="run", help="default log name: slipfork-<label>.log"
    )
    parser.add_argument(
        "--no-retry", action="store_true", help="never rerun a host-resource failure"
    )
    options = parser.parse_args(args[:cut])
    command = args[cut + 1 :]
    if not command:
        print(
            "keep_log: nothing after `--`; next: keep_log.py run --log <file> -- <cmd...>",
            file=sys.stderr,
        )
        return 2
    log = (
        options.log
        if options.log is not None
        else default_log_dir() / f"slipfork-{options.label}.log"
    )
    try:
        return LoggedRun(log, retry=not options.no_retry).run(command)
    except KeyboardInterrupt:
        return 130


def main(argv: list[str] | None = None) -> int:
    args = sys.argv[1:] if argv is None else argv
    if args == ["pids"]:
        line = PidFacts().line()
        if line is not None:
            print(line)
        return 0
    if args[:1] == ["run"]:
        return _run(args[1:])
    print(USAGE, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
