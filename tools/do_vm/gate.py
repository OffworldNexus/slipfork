"""The lab VM gate: one exclusive `flock` that serializes every VM-touching `do_vm.py` run.

The gate is a lock file (default `/var/tmp/slipfork-vm-gate.lock`). After it acquires the lock the
holder records `<pid> <start-epoch> <command>` in that file, so a waiter can name the holder and how
long it has held the gate. This module reads no environment and probes no /proc: `cli.py`, the
composition root, passes the kernel readers (`KernelView`) and the clock in. A caller that holds the
lock through `flock FILE cmd` keeps it on a descriptor this process inherits; that is recognised
read-only, without taking any lock, by a `/proc/locks` owner that is one of our ancestors.
"""

from __future__ import annotations

import fcntl
import os
import time
from collections.abc import Callable, Iterator
from contextlib import contextmanager
from dataclasses import dataclass
from pathlib import Path
from typing import TextIO

from do_vm.config import HarnessError

DEFAULT_GATE_LOCK = Path("/var/tmp/slipfork-vm-gate.lock")
DEFAULT_WAIT_SECONDS = 3600
POLL_SECONDS = 1.0
NON_TTY_REPORT_SECONDS = 10.0
COMMAND_MAX_CHARS = 160
MAX_ANCESTOR_DEPTH = 64


@dataclass(frozen=True)
class KernelView:
    """Read-only kernel facts for the inherited-holder check; `cli.py` supplies the readers.

    `open_fds()` lists this process's descriptors. `flock_holders()` yields `(owner pid,
    "<major>:<minor>:<inode>")` for every FLOCK line of /proc/locks. `parent_of(pid)` returns a
    process's parent pid, or None when it is unknown.
    """

    open_fds: Callable[[], list[int]]
    flock_holders: Callable[[], list[tuple[int, str]]]
    parent_of: Callable[[int], int | None]


@dataclass(frozen=True)
class Holder:
    """The gate holder as it recorded itself: pid, start epoch (when known), and command line."""

    pid: int
    started: int | None
    command: str

    def who(self) -> str:
        return f"{self.pid} {self.command}".rstrip()


def _elapsed(seconds: float) -> str:
    total = int(max(0.0, seconds))
    if total < 60:
        return f"{total}s"
    minutes, rest = divmod(total, 60)
    if minutes < 60:
        return f"{minutes}m{rest:02d}s"
    hours, minutes = divmod(minutes, 60)
    return f"{hours}h{minutes:02d}m"


def _read_holder(path: Path) -> Holder | None:
    """The holder's record, or None when the file is unreadable or carries no pid."""
    try:
        first = path.read_text(encoding="utf-8", errors="replace").split("\n", 1)[0]
    except OSError:
        return None
    fields = first.strip().split(" ", 2)
    if not fields or not fields[0].isdigit():
        return None
    if len(fields) > 1 and fields[1].isdigit():
        command = fields[2] if len(fields) > 2 else ""
        return Holder(int(fields[0]), int(fields[1]), command)
    return Holder(int(fields[0]), None, " ".join(fields[1:]))


def _held_for(holder: Holder | None, waited: float, now: float) -> float:
    """How long the holder has held the gate, or our own wait when its start is not recorded."""
    if holder is not None and holder.started is not None:
        return max(0.0, now - holder.started)
    return waited


def _who(holder: Holder | None) -> str:
    return holder.who() if holder is not None else "unknown"


def _try_lock(fd: int) -> bool:
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        return False
    except OSError as error:
        raise HarnessError(f"cannot take the lab VM gate: {error}") from error
    return True


class VmGate:
    """One exclusive hold on the lab VM gate, taken around a whole command with `hold()`.

    `deadline_seconds` bounds the wait for a holder. `caller_holds` says the caller already holds
    the gate (`SLIPFORK_VM_GATE_HELD`), so nothing is locked here. `stream` carries the live wait
    line and the one-line notices: a TTY gets an in-place line, anything else a line every 10 s.
    """

    def __init__(
        self,
        *,
        lock_path: Path,
        command: str,
        deadline_seconds: int,
        caller_holds: bool,
        stream: TextIO,
        kernel: KernelView,
        clock: Callable[[], float],
        poll_seconds: float = POLL_SECONDS,
    ) -> None:
        self._lock_path = lock_path
        self._command = " ".join(command.split())[:COMMAND_MAX_CHARS]
        self._deadline = float(deadline_seconds)
        self._caller_holds = caller_holds
        self._stream = stream
        self._kernel = kernel
        self._clock = clock
        self._poll = poll_seconds
        self._fd: int | None = None
        self._writable = False
        self._waited = False
        self._live_width = 0
        self._last_report: float | None = None

    @contextmanager
    def hold(self) -> Iterator[None]:
        self.acquire()
        try:
            yield
        finally:
            self.release()

    def acquire(self) -> None:
        if self._caller_holds:
            self._say(
                "lab VM gate already held by the caller (SLIPFORK_VM_GATE_HELD=1)"
            )
            return
        fd, writable = self._open()
        try:
            inherited = self._lock_or_inherited(fd)
        except BaseException:
            os.close(fd)
            raise
        if inherited is not None:
            os.close(fd)
            self._say(
                f"lab VM gate already held by an inherited flock on fd {inherited}"
            )
            return
        self._fd, self._writable = fd, writable
        self._record_holder(fd)
        if self._waited:
            self._say("acquired the lab VM gate")

    def release(self) -> None:
        fd, self._fd = self._fd, None
        if fd is None:
            return
        try:
            if self._writable:
                try:
                    os.ftruncate(fd, 0)
                except OSError:
                    pass
            fcntl.flock(fd, fcntl.LOCK_UN)
        finally:
            os.close(fd)

    def _open(self) -> tuple[int, bool]:
        try:
            return os.open(self._lock_path, os.O_RDWR | os.O_CREAT, 0o644), True
        except OSError as error:
            try:
                return os.open(self._lock_path, os.O_RDONLY), False
            except OSError:
                raise HarnessError(
                    f"cannot open the lab VM gate {self._lock_path}: "
                    f"{error.strerror or error}\n"
                    "next: set SLIPFORK_VM_GATE_LOCK to a path you can open"
                ) from error

    def _lock_or_inherited(self, fd: int) -> int | None:
        """Take the gate on `fd` (None), or return the inherited descriptor that already holds it.

        Each round tries our own lock first; only a failed try consults the kernel, and that
        consultation takes no lock. A holder that releases in between simply makes the next round
        succeed.
        """
        started = self._clock()
        while True:
            if _try_lock(fd):
                return None
            inherited = self._inherited_holder(fd)
            if inherited is not None:
                return inherited
            now = self._clock()
            waited = now - started
            holder = _read_holder(self._lock_path)
            self._report_wait(holder, waited)
            if waited >= self._deadline:
                raise HarnessError(
                    f"the lab VM gate is still held by {_who(holder)} after "
                    f"{_elapsed(_held_for(holder, waited, now))}\n"
                    "next: wait for that run to finish, or raise SLIPFORK_VM_GATE_TIMEOUT "
                    f"(now {int(self._deadline)}s)"
                )
            time.sleep(min(self._poll, self._deadline - waited))

    def _inherited_holder(self, fd: int) -> int | None:
        """An inherited descriptor on the gate's file whose lock belongs to one of our ancestors.

        Read-only: `/proc/locks` names the lock owner, and `flock FILE cmd` keeps its owner waiting
        for `cmd`, so an ancestor owner cannot release the lock while we run. A lock owned by any
        other process is a real holder: this returns None and the caller waits for it.
        """
        try:
            target = os.fstat(fd)
        except OSError:
            return None
        key = f"{os.major(target.st_dev):02x}:{os.minor(target.st_dev):02x}:{target.st_ino}"
        owners = {pid for pid, where in self._kernel.flock_holders() if where == key}
        if not owners or not owners & self._ancestors():
            return None
        for number in self._kernel.open_fds():
            if number == fd:
                continue
            try:
                same = os.fstat(number)
            except OSError:
                continue
            if (same.st_dev, same.st_ino) == (target.st_dev, target.st_ino):
                return number
        return None

    def _ancestors(self) -> set[int]:
        found: set[int] = set()
        pid = os.getpid()
        for _ in range(MAX_ANCESTOR_DEPTH):
            parent = self._kernel.parent_of(pid)
            if parent is None or parent <= 1 or parent in found:
                break
            found.add(parent)
            pid = parent
        return found

    def _record_holder(self, fd: int) -> None:
        if not self._writable:
            return
        line = f"{os.getpid()} {int(self._clock())} {self._command}\n".encode()
        try:
            os.ftruncate(fd, 0)
            os.pwrite(fd, line, 0)
        except OSError:
            pass  # best effort: waiters then name the holder as `unknown`

    def _report_wait(self, holder: Holder | None, waited: float) -> None:
        self._waited = True
        now = self._clock()
        line = self._wait_line(holder, waited, now)
        if self._stream.isatty():
            pad = max(0, self._live_width - len(line))
            self._stream.write("\r" + line + " " * pad)
            self._live_width = max(self._live_width, len(line))
            self._stream.flush()
            return
        if (
            self._last_report is None
            or now - self._last_report >= NON_TTY_REPORT_SECONDS
        ):
            self._stream.write(line + "\n")
            self._stream.flush()
            self._last_report = now

    @staticmethod
    def _wait_line(holder: Holder | None, waited: float, now: float) -> str:
        prefix = "waiting for the lab VM gate: held by"
        if holder is None:
            return f"{prefix} unknown, waited {_elapsed(waited)}"
        if holder.started is None:
            return f"{prefix} {holder.who()}, waited {_elapsed(waited)}"
        return f"{prefix} {holder.who()} for {_elapsed(now - holder.started)}"

    def _say(self, text: str) -> None:
        if self._live_width:
            self._stream.write("\r" + " " * self._live_width + "\r")
            self._live_width = 0
        self._stream.write(text + "\n")
        self._stream.flush()
