"""`do_vm.py suite`: one sync, then `cargo test` as the suite user, under one gate hold.

Every run goes through `run_suite_command`, the one runner `do_vm.py test` uses, so no caller
hand-writes a `runuser`/`env -i` wrapper. Runs stream live. A failed run never stops the repeats:
a flake proof counts every run. The end-of-run lab daemon reap is `test`'s own (`suite.finish_run`).
`--cold-store` runs `test`'s reap and store reset (`suite.reset_cold_store`) before every run.
"""

from __future__ import annotations

import argparse
import time
from do_vm.config import HarnessError
from do_vm.doctl import single_droplet
from do_vm.gate_load import reap_at_hold_end, report_load
from do_vm.identity import load_identity
from do_vm.ssh import forwarded_command, known_hosts_for
from do_vm.suite import (
    cargo_command,
    finish_run,
    reset_cold_store,
    run_suite_command,
)
from do_vm.sync import sync_tree

# The VM gate is shared across leads, so one hold must stay short: the repeat count is capped.
MAX_REPEAT = 10

SUITE_DESCRIPTION = (
    "Take the lab VM gate once (`main` holds it for the whole call), run the same steps as "
    "`sync`, then run `cargo test <args>` on the VM as the `slipfork` suite user, in the same "
    f"environment as `do_vm.py test`. `--repeat N` (1 to {MAX_REPEAT}, default 1) runs it N "
    "times in that one hold; a failed run does not stop the next, and the exit is the first "
    "failing run's (or 0). Lab daemons are reaped at the end, as `test` does. Each hold prints "
    "the VM load first and reaps orphaned busy loops at the end. `suite` does not "
    "run `test`'s docker-absent check. `--cold-store` (default off) also runs `test`'s "
    "leaked-daemon reap and cold-store reset before every run, so each run starts from a "
    "cold image store: the cold-store suite (`slipfork/critical_status_live`) needs that, and "
    "a warm store at run 2 would silently change what it asserts. Without the flag the store "
    "stays warm across runs. `sync` "
    "restarts slipfork.service: one sync per hold; never hold the gate idle."
)


def checked_suite_args(remote: list[str], repeat: int) -> list[str]:
    """The cargo arguments after `--`, or a refusal. `main` calls this before the gate wait."""
    forwarded = forwarded_command(remote)
    if not forwarded:
        raise HarnessError(
            "suite needs cargo test arguments after `--`\n"
            "next: tools/do_vm.py suite -- -p <package> --features <package>/live "
            "--test <test> -- --test-threads=1"
        )
    if repeat < 1:
        raise HarnessError(
            f"--repeat must be at least 1, got {repeat}\n"
            "next: tools/do_vm.py suite -- <cargo test args>"
        )
    if repeat > MAX_REPEAT:
        raise HarnessError(
            f"--repeat {repeat} is above the cap of {MAX_REPEAT}: the VM gate is shared "
            "across leads, so one hold must stay short\n"
            f"next: run at most {MAX_REPEAT} per hold, as separate `suite --repeat` calls"
        )
    return forwarded


def phase_line(step: int, total: int, text: str, elapsed: float | None = None) -> str:
    """`[step/total] text`, with ` (12.3s)` appended once the step has an elapsed time."""
    line = f"[{step}/{total}] {text}"
    return line if elapsed is None else f"{line} ({elapsed:.1f}s)"


def summary_line(runs: int, passed: int, failed: int) -> str:
    return f"{runs} runs: {passed} passed, {failed} failed"


def suite_phase_total(runs: int, cold_store: bool) -> int:
    """The phase count: the sync, one phase per run (a reset phase first with `--cold-store`),
    and the reap."""
    per_run = 2 if cold_store else 1
    return 1 + runs * per_run + 1


def run_phase_steps(run: int, cold_store: bool) -> tuple[int, int]:
    """The `(first, suite)` step numbers of 1-based run `run`: its first phase and its run phase.

    Step 1 is the sync. Without `--cold-store` a run is one phase, so both numbers are equal.
    """
    per_run = 2 if cold_store else 1
    first = 2 + (run - 1) * per_run
    return first, first + per_run - 1


def cmd_suite(args: argparse.Namespace) -> int:
    # `main` checked the arguments before the gate wait and stored them on the namespace.
    cargo_args: list[str] = args.cargo_args
    identity_path = args.identity[0] if args.identity else None
    runs = args.repeat
    cold_store = args.cold_store
    total = suite_phase_total(runs, cold_store)
    command = cargo_command(cargo_args)
    # Resolve the identity, droplet and host-key file before the sync can restart anything.
    identity = load_identity(identity_path, home=args.home)
    droplet = single_droplet(args.doctl)
    known_hosts = known_hosts_for(args.root, droplet)
    # The VM load comes first, so a hold that starts on a loaded VM says so before it syncs.
    report_load(droplet, known_hosts, identity)

    print(phase_line(1, total, "sync the tree to the VM"), flush=True)
    started = time.monotonic()
    # `main` holds the gate for the whole call: this sync and every run share one hold.
    sync_tree(args, identity_path=identity_path)
    print(phase_line(1, total, "sync: done", time.monotonic() - started), flush=True)

    codes: list[int] = []
    for run in range(1, runs + 1):
        first, step = run_phase_steps(run, cold_store)
        if cold_store:
            print(
                phase_line(first, total, f"run {run}/{runs}: cold store reset"),
                flush=True,
            )
            started = time.monotonic()
            reset_cold_store(droplet, known_hosts, identity)
            print(
                phase_line(
                    first,
                    total,
                    f"run {run}/{runs}: cold store reset done",
                    time.monotonic() - started,
                ),
                flush=True,
            )
        print(phase_line(step, total, f"run {run}/{runs}: {command}"), flush=True)
        started = time.monotonic()
        result = run_suite_command(droplet, known_hosts, identity, command)
        codes.append(result.returncode)
        verdict = (
            "passed" if result.returncode == 0 else f"failed, exit {result.returncode}"
        )
        print(
            phase_line(
                step, total, f"run {run}/{runs}: {verdict}", time.monotonic() - started
            ),
            flush=True,
        )

    failed = [code for code in codes if code != 0]
    first_failure = failed[0] if failed else 0
    print(
        phase_line(total, total, "reap lab daemons, check slipfork.service"),
        flush=True,
    )
    try:
        rc = finish_run(droplet, known_hosts, identity, first_failure)
    finally:
        # After the lab-daemon reap and the unit check. It only warns, so it never replaces their result.
        reap_at_hold_end(droplet, known_hosts, identity)
    if runs > 1:
        print(summary_line(runs, runs - len(failed), len(failed)), flush=True)
    return rc
