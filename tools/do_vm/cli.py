"""The argparse surface and `main` entry point for `tools/do_vm.py`: the composition root."""

from __future__ import annotations

import argparse
import os
import sys
import time
from pathlib import Path
from typing import TextIO
from do_vm.budget import DEFAULT_BUDGET_DIR, DEFAULT_BUDGET_MINUTES, VmBudget
from do_vm.config import (
    DEFAULT_REGION,
    DEFAULT_SIZE,
    DEFAULT_VOLUME_GB,
    HarnessError,
    ProvisioningError,
)
from do_vm.doctl import Doctl
from do_vm.down import cmd_down
from do_vm.gate import DEFAULT_GATE_LOCK, DEFAULT_WAIT_SECONDS, KernelView, VmGate
from do_vm.identity import default_identity_path
from do_vm.proc import repo_root, run_process
from do_vm.reap import REAP_DESCRIPTION, cmd_reap, non_negative_int
from do_vm.reap_script import DEFAULT_MAX_ENTRIES, DEFAULT_OLDER_THAN_HOURS
from do_vm.run_synced import RUN_SYNCED_DESCRIPTION, checked_command, cmd_run_synced
from do_vm.status import cmd_ssh, cmd_status
from do_vm.suite import cmd_test
from do_vm.suite_run import MAX_REPEAT, SUITE_DESCRIPTION, checked_suite_args, cmd_suite
from do_vm.sync import cmd_sync
from do_vm.up import cmd_up

GATE_LOCK_ENV = "SLIPFORK_VM_GATE_LOCK"
GATE_HELD_ENV = "SLIPFORK_VM_GATE_HELD"
GATE_TIMEOUT_ENV = "SLIPFORK_VM_GATE_TIMEOUT"
BUDGET_DIR_ENV = "SLIPFORK_VM_BUDGET_DIR"
BUDGET_MINUTES_ENV = "SLIPFORK_VM_BUDGET_MINUTES"


def _add_identity(
    parser: argparse.ArgumentParser, *, home: Path, for_up: bool = False
) -> None:
    default = default_identity_path(home)
    if for_up:
        help_text = (
            "additional SSH public key installed for root and slipfork (repeatable); the "
            f"default {default} is always the transport identity"
        )
    else:
        help_text = f"SSH private key (default: {default}); repeatable, the first listed path is used"
    parser.add_argument(
        "--identity",
        action="append",
        default=[],
        metavar="PATH",
        help=help_text,
    )


def build_parser(home: Path) -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="tools/do_vm.py",
        description=(
            "DigitalOcean dev-VM harness: Btrfs volume, Docker-free/Rust, :80 socket activation."
        ),
        epilog=(
            "VM gate: sync, test, suite, ssh, reap and run-synced hold the lab VM gate "
            "(/var/tmp/slipfork-vm-gate.lock) for their whole run; up, down and status do not. "
            "See specs/03-under-the-hood.md."
        ),
    )
    commands = parser.add_subparsers(dest="command", required=True, metavar="command")

    up = commands.add_parser(
        "up",
        help="create or reconcile the tagged droplet + Btrfs volume",
        description=(
            "Does not take the lab VM gate. Use `sync` or `run-synced` to change the VM tree."
        ),
    )
    up.add_argument(
        "--region",
        default=DEFAULT_REGION,
        help=f"DigitalOcean region (default: {DEFAULT_REGION})",
    )
    up.add_argument(
        "--size",
        default=DEFAULT_SIZE,
        help=f"droplet size slug (default: {DEFAULT_SIZE})",
    )
    up.add_argument(
        "--volume-gb",
        type=int,
        default=DEFAULT_VOLUME_GB,
        help=f"block-storage volume size in GiB (default: {DEFAULT_VOLUME_GB})",
    )
    _add_identity(up, home=home, for_up=True)
    up.add_argument(
        "--authorized-key",
        action="append",
        default=[],
        metavar="PATH",
        help=(
            "install this public-key file for root and slipfork after boot (repeatable; "
            "idempotent via sort -u)"
        ),
    )
    up.add_argument(
        "--format-blank",
        action="store_true",
        help=(
            "format a pre-existing blank volume after proving its first 8 MiB are all zero; "
            "DESTROYS any data on the volume; never overrides a detected foreign signature"
        ),
    )
    up.add_argument(
        "--yes", action="store_true", help="skip the cost confirmation prompt"
    )
    up.set_defaults(handler=cmd_up, gated=False)

    status = commands.add_parser(
        "status",
        help="report tagged droplet and volume state",
        description="Read-only. Does not take the lab VM gate.",
    )
    _add_identity(status, home=home)
    status.set_defaults(handler=cmd_status, gated=False)

    sync = commands.add_parser(
        "sync",
        help="sync the tree to the VM, seed the demo, install the product",
        description=(
            "Replace the remote tree, seed support/demo once, build the product binaries "
            "(derived from `cargo metadata`), install them into /usr/local/bin, and run "
            "`slipfork daemon install` so slipfork.socket owns :80 (a build without the "
            "verb installs the binaries and skips :80 with one stderr line). "
            "Disclosure: this stops slipfork.socket/slipfork.service and `daemon install` hands "
            "the control socket over from any running slipfork daemon, so every running world's "
            "processes stop until the next `slipfork up`."
        ),
    )
    sync.set_defaults(handler=cmd_sync, gated=True)

    test = commands.add_parser(
        "test",
        help="stream the live Btrfs kernel conformance suites",
        description=(
            "Build and install the product (same steps and the same daemon stop/handover "
            "disclosure as `sync`), then stream the Makefile LIVE_SUITES (one source of truth) "
            "one at a time, then reap lab daemons and check slipfork.service; either failing "
            "fails the run."
        ),
    )
    _add_identity(test, home=home)
    test.set_defaults(handler=cmd_test, gated=True)

    suite = commands.add_parser(
        "suite",
        help="run cargo test on the VM as the suite user: one sync, one gate hold",
        description=SUITE_DESCRIPTION,
    )
    _add_identity(suite, home=home)
    suite.add_argument(
        "--repeat",
        type=int,
        default=1,
        metavar="N",
        help=f"run the same cargo test N times in one hold (1 to {MAX_REPEAT}; default: 1)",
    )
    suite.add_argument(
        "--cold-store",
        action="store_true",
        help=(
            "before every run, reap leaked lab daemons and reset the cold image store, as "
            "`test` does (default: off)"
        ),
    )
    suite.add_argument(
        "remote",
        nargs=argparse.REMAINDER,
        metavar="-- <cargo test args> ...",
        help="the arguments after `cargo test`, run on the VM as the suite user",
    )
    suite.set_defaults(handler=cmd_suite, gated=True)

    ssh = commands.add_parser("ssh", help="open an interactive root SSH session")
    _add_identity(ssh, home=home)
    ssh.add_argument(
        "remote",
        nargs=argparse.REMAINDER,
        metavar="-- <remote command>",
        help="run this command in the owner envelope instead of an interactive shell",
    )
    ssh.set_defaults(handler=cmd_ssh, gated=True)

    run_synced = commands.add_parser(
        "run-synced",
        help="sync, then run one command as root on the VM under one gate hold",
        description=RUN_SYNCED_DESCRIPTION,
    )
    _add_identity(run_synced, home=home)
    run_synced.add_argument(
        "remote",
        nargs=argparse.REMAINDER,
        metavar="-- <command> ...",
        help="the command to run as root on the VM after the sync, in the owner envelope",
    )
    run_synced.set_defaults(handler=cmd_run_synced, gated=True)

    down = commands.add_parser(
        "down",
        help="destroy the tagged droplet (keeps the volume by default)",
        description="Does not take the lab VM gate.",
    )
    down.add_argument(
        "--yes", action="store_true", help="skip the destructive confirmation prompt"
    )
    down.add_argument(
        "--delete-volume",
        action="store_true",
        help="also destroy the tagged Btrfs volume and its worlds",
    )
    down.set_defaults(handler=cmd_down, gated=False)

    reap = commands.add_parser(
        "reap",
        help="remove leaked lab-VM scratch (dry-run by default)",
        description=REAP_DESCRIPTION,
    )
    reap.add_argument(
        "--older-than",
        type=non_negative_int,
        default=DEFAULT_OLDER_THAN_HOURS,
        metavar="HOURS",
        help=f"only entries whose own mtime is older than HOURS (default: {DEFAULT_OLDER_THAN_HOURS})",
    )
    reap.add_argument(
        "--max",
        type=non_negative_int,
        default=DEFAULT_MAX_ENTRIES,
        metavar="N",
        help=f"remove at most N entries per run, oldest first (default: {DEFAULT_MAX_ENTRIES})",
    )
    reap.add_argument(
        "--apply",
        action="store_true",
        help="remove the entries the dry-run table marks `remove` (absent: print the table only)",
    )
    _add_identity(reap, home=home)
    reap.set_defaults(handler=cmd_reap, gated=True)
    return parser


def _wait_seconds(raw: str) -> int:
    if not raw:
        return DEFAULT_WAIT_SECONDS
    if not raw.isdigit():
        raise HarnessError(
            f"{GATE_TIMEOUT_ENV} must be a whole number of seconds, got {raw!r}\n"
            f"next: unset it to wait {DEFAULT_WAIT_SECONDS}s, or set {GATE_TIMEOUT_ENV}=3600"
        )
    return int(raw)


def _open_fds() -> list[int]:
    return [int(name) for name in os.listdir("/proc/self/fd") if name.isdigit()]


def _flock_holders() -> list[tuple[int, str]]:
    """`(owner pid, "<major>:<minor>:<inode>")` per granted FLOCK line; empty when unreadable."""
    try:
        lines = Path("/proc/locks").read_text(encoding="utf-8").splitlines()
    except OSError:
        return []
    holders: list[tuple[int, str]] = []
    for line in lines:
        # "1: FLOCK  ADVISORY  WRITE 12345 08:02:1234567 0 EOF"; waiters read "1: -> FLOCK".
        fields = line.split()
        if len(fields) >= 6 and fields[1] == "FLOCK" and fields[4].isdigit():
            holders.append((int(fields[4]), fields[5]))
    return holders


def _parent_of(pid: int) -> int | None:
    try:
        stat = Path(f"/proc/{pid}/stat").read_text(encoding="utf-8")
    except OSError:
        return None
    # The comm field may hold spaces or parentheses: the fields resume after the last ")".
    fields = stat.rsplit(")", 1)[-1].split()
    return int(fields[1]) if len(fields) > 1 and fields[1].isdigit() else None


def gate_from_environment(*, command: str, stream: TextIO) -> VmGate:
    """The composition root's gate: read the variables and the /proc readers here, pass values in."""
    env = os.environ
    lock_path = env.get(GATE_LOCK_ENV, "").strip() or str(DEFAULT_GATE_LOCK)
    return VmGate(
        lock_path=Path(lock_path),
        command=command,
        deadline_seconds=_wait_seconds(env.get(GATE_TIMEOUT_ENV, "").strip()),
        caller_holds=env.get(GATE_HELD_ENV, "").strip() not in {"", "0"},
        stream=stream,
        kernel=KernelView(
            open_fds=_open_fds, flock_holders=_flock_holders, parent_of=_parent_of
        ),
        clock=time.time,
    )


def budget_from_environment(root: Path) -> VmBudget:
    """The composition root's VM budget: the branch, the ledger directory and the granted minutes."""
    env = os.environ
    minutes = env.get(BUDGET_MINUTES_ENV, "").strip() or str(DEFAULT_BUDGET_MINUTES)
    if not minutes.isdigit():
        raise HarnessError(
            f"{BUDGET_MINUTES_ENV} must be a whole number of minutes, got {minutes!r}\n"
            f"next: unset it for the default of {DEFAULT_BUDGET_MINUTES}"
        )
    branch = run_process(
        ["git", "-C", str(root), "rev-parse", "--abbrev-ref", "HEAD"], check=False
    )
    return VmBudget(
        directory=Path(env.get(BUDGET_DIR_ENV, "").strip() or DEFAULT_BUDGET_DIR),
        branch=branch.stdout.strip() or "HEAD",
        minutes=int(minutes),
    )


def main(argv: list[str] | None = None) -> int:
    home = Path.home()
    parser = build_parser(home)
    args = parser.parse_args(argv)
    try:
        args.doctl = Doctl()
        args.root = repo_root()
        args.home = home
        if args.command == "run-synced":
            checked_command(args.remote)  # refuse now, before any wait on the gate
        if args.command == "suite":
            args.cargo_args = checked_suite_args(
                args.remote, args.repeat
            )  # before the gate
        if not args.gated:
            return int(args.handler(args))
        # The holder records only the subcommand name: the lock file is world-readable.
        gate = gate_from_environment(
            command=f"do_vm.py {args.command}", stream=sys.stderr
        )
        budget = budget_from_environment(args.root)
        budget.check(args.command)
        with gate.hold(), budget.charge(args.command):
            return int(args.handler(args))
    except ProvisioningError as error:
        print(f"error: {error}", file=sys.stderr)
        return error.returncode
    except HarnessError as error:
        print(f"error: {error}", file=sys.stderr)
        return 2
