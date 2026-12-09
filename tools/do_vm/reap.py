"""`do_vm.py reap`: stream the reap script to the VM over SSH and print its table.

The script is one `bash -c` operand of the ssh remote string, with stdin closed, so nothing it runs
can consume the script. Progress lines stream live; the `reap` records are collected and parsed by
`reap_report`. The decision lives in `reap_script`.
"""

from __future__ import annotations

import argparse
import os
import shlex
import subprocess
import sys
from pathlib import Path

from do_vm.config import STATE_DIR, HarnessError, Identity, Droplet
from do_vm.doctl import single_droplet
from do_vm.identity import load_identity
from do_vm.reap_report import parse_reap_output, render_table
from do_vm.reap_script import render_reap_script
from do_vm.ssh import known_hosts_for, ssh_argv

REAP_DESCRIPTION = (
    "Dry-run by default: prints the table and removes nothing. --apply removes the entries marked "
    "`remove`. An entry is removed only when ALL hold: (1) its whole name matches a Slipfork "
    "live-suite pattern (tools/do_vm/scratch_names.py); (2) its own mtime is older than "
    "--older-than hours; (3) it is owned by the `slipfork` user; (4) it is a real directory, not a "
    "symlink, not a mount point, has no mount under it, and no process has it open or as its cwd "
    "or root. At most --max entries per run, oldest first. Read the dry-run table before --apply."
)


def non_negative_int(text: str) -> int:
    try:
        value = int(text)
    except ValueError as error:
        raise argparse.ArgumentTypeError(f"not an integer: {text!r}") from error
    if value < 0:
        raise argparse.ArgumentTypeError(f"must be zero or more, got {value}")
    return value


def _stream_reap(
    droplet: Droplet, known_hosts: Path, identity: Identity, script: str
) -> str:
    """Run the script as one `bash -c` operand; print progress live and return the records."""
    argv = ssh_argv(droplet, known_hosts, identity, f"bash -c {shlex.quote(script)}")
    try:
        process = subprocess.Popen(
            argv, stdin=subprocess.DEVNULL, stderr=subprocess.PIPE
        )
    except OSError as error:
        raise HarnessError(f"could not execute `ssh`: {error}") from error
    if process.stderr is None:
        raise HarnessError("could not open the SSH stderr pipe")
    records: list[str] = []
    for raw in process.stderr:
        line = raw.decode("utf-8", "replace").rstrip("\n")
        if line.startswith("reap\t"):
            records.append(line)
        else:
            print(line, file=sys.stderr, flush=True)
    returncode = process.wait()
    if returncode == 255:
        raise HarnessError(
            f"cannot reach {droplet.ip} over SSH; next: tools/do_vm.py status"
        )
    if returncode != 0:
        raise HarnessError(
            f"reap on {droplet.ip} failed ({returncode}); next: tools/do_vm.py ssh, then re-run"
        )
    return "\n".join(records)


def cmd_reap(args: argparse.Namespace) -> int:
    identity = load_identity(
        args.identity[0] if args.identity else None, home=args.home
    )
    droplet = single_droplet(args.doctl)
    known_hosts = known_hosts_for(args.root, droplet)
    script = render_reap_script(
        older_than_hours=args.older_than, max_entries=args.max, apply=args.apply
    )
    records = _stream_reap(droplet, known_hosts, identity, script)
    report = parse_reap_output(records, root=STATE_DIR)
    color = sys.stdout.isatty() and os.environ.get("NO_COLOR") is None
    print(render_table(report, color=color))
    return 0
