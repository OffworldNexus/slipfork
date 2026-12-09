"""Subprocess, JSON and parsing helpers shared by every surface."""

from __future__ import annotations

import signal
import subprocess
import sys
import time
from collections.abc import Callable
from pathlib import Path
from typing import Any, TypeVar
import guard
from do_vm.config import TAG, READY_POLL_SECONDS, HarnessError


T = TypeVar("T")


def _pass_interrupt_to_child(_signum: int, _frame: object) -> None:
    """A SIGINT handler that does nothing: the child on this terminal receives Ctrl-C itself."""


def run_inherited(argv: list[str]) -> int:
    """Run `argv` on this terminal and stdio, wait for it, and return its exit status.

    A signal that ends the child is reported as 128 + its number. While the child runs, SIGINT
    lands on the child (same foreground group) and not on this process, so the VM gate is released
    only after the child exits. The handler is a no-op rather than SIG_IGN, because exec would
    pass SIG_IGN down and the child would ignore Ctrl-C too.
    """
    previous = signal.getsignal(signal.SIGINT)
    signal.signal(signal.SIGINT, _pass_interrupt_to_child)
    try:
        completed = subprocess.run(argv, check=False)
    except OSError as error:
        raise HarnessError(f"could not execute `{argv[0]}`: {error}") from error
    finally:
        signal.signal(
            signal.SIGINT, previous if previous is not None else signal.SIG_DFL
        )
    return (
        128 - completed.returncode if completed.returncode < 0 else completed.returncode
    )


def process_detail(probe: subprocess.CompletedProcess[str]) -> str:
    return (probe.stderr or probe.stdout or "").strip()


def _short(argv: list[str]) -> str:
    head = " ".join(argv[:5])
    return head if len(argv) <= 5 else f"{head} ..."


def run_process(
    argv: list[str],
    *,
    cwd: Path | None = None,
    capture: bool = True,
    check: bool = True,
    input_text: str | None = None,
) -> subprocess.CompletedProcess[str]:
    try:
        result = subprocess.run(
            argv,
            cwd=cwd,
            input=input_text,
            capture_output=capture,
            text=True,
            check=False,
        )
    except OSError as error:
        raise HarnessError(f"could not execute `{argv[0]}`: {error}") from error
    if check and result.returncode != 0:
        raise HarnessError(
            f"command failed ({result.returncode}): {_short(argv)}: {process_detail(result)}"
        )
    return result


def stream_process(argv: list[str]) -> subprocess.Popen[bytes]:
    """The single streaming-process seam (stdin/stdout pipes owned by the caller)."""
    try:
        return subprocess.Popen(argv, stdin=subprocess.PIPE, stderr=subprocess.PIPE)
    except OSError as error:
        raise HarnessError(f"could not execute `{argv[0]}`: {error}") from error


def json_list(value: Any, what: str) -> list[Any]:
    if not isinstance(value, list):
        raise HarnessError(f"doctl {what} did not return a JSON list")
    return value


def doctl_slug(value: Any) -> str:
    if not isinstance(value, dict) or not isinstance(value.get("slug"), str):
        raise HarnessError(f"doctl returned a malformed region/size object: {value!r}")
    return value["slug"]


def optional_int(value: Any) -> int | None:
    return int(value) if isinstance(value, int) else None


def str_set(value: Any, what: str) -> frozenset[str]:
    if not isinstance(value, list) or not all(isinstance(item, str) for item in value):
        raise HarnessError(f"doctl returned malformed {what}: {value!r}")
    return frozenset(value)


def int_set(value: Any, what: str) -> frozenset[int]:
    if not isinstance(value, list) or not all(
        isinstance(item, int) and not isinstance(item, bool) for item in value
    ):
        raise HarnessError(f"doctl returned malformed {what}: {value!r}")
    return frozenset(value)


def str_tuple(value: Any, what: str) -> tuple[str, ...]:
    if not isinstance(value, list) or not all(isinstance(item, str) for item in value):
        raise HarnessError(f"doctl returned malformed {what}: {value!r}")
    return tuple(value)


def repo_root() -> Path:
    try:
        return guard.repository_root(Path.cwd())
    except guard.GuardError as error:
        raise HarnessError(str(error)) from error


def wait_until(
    probe: Callable[[], T | None],
    *,
    timeout_seconds: int,
    on_timeout: Callable[[], HarnessError],
) -> T:
    """Poll `probe` until it returns a value; raise `on_timeout()` at the deadline."""
    deadline = time.monotonic() + timeout_seconds
    while True:
        value = probe()
        if value is not None:
            return value
        if time.monotonic() >= deadline:
            raise on_timeout()
        time.sleep(READY_POLL_SECONDS)


def confirm_prompt(question: str, assume_yes: bool) -> None:
    if assume_yes:
        return
    if not sys.stdin.isatty():
        raise HarnessError(
            f"{question}: refusing without confirmation in a non-interactive shell; "
            "re-run with --yes"
        )
    if input(f"{question} [y/N] ").strip().lower() not in {"y", "yes"}:
        raise HarnessError("aborted by user")


def at_most_one(label: str, items: list[T]) -> T | None:
    if len(items) > 1:
        raise HarnessError(
            f"{len(items)} {label}s carry tag {TAG}; run `tools/do_vm.py down --yes`"
        )
    return items[0] if items else None


def exactly_one(label: str, items: list[T]) -> T:
    if len(items) != 1:
        raise HarnessError(
            f"expected exactly one {label} tagged {TAG} after create, found {len(items)}"
        )
    return items[0]
