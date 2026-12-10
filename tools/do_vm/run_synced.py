"""`do_vm.py run-synced`: one VM gate hold, one sync, then one command on the VM as root."""

from __future__ import annotations

import argparse
from do_vm.config import HarnessError
from do_vm.doctl import single_droplet
from do_vm.gate_load import reap_at_hold_end, report_load
from do_vm.identity import load_identity
from do_vm.proc import run_inherited
from do_vm.ssh import forwarded_command, known_hosts_for, owner_command_argv
from do_vm.sync import sync_tree

RUN_SYNCED_DESCRIPTION = (
    "Take the lab VM gate once (`main` holds it for the whole call), run the same steps as "
    "`sync`, then run <command> on the VM as ROOT, in the owner envelope, exactly as "
    "`ssh -- <command>` does, and exit with its status. The hold prints the VM load first and "
    "reaps orphaned busy loops after the command. Live suites do not belong here: use "
    "`suite`, which runs them as the suite user. `sync` restarts slipfork.service on the VM: "
    "one sync per hold; do not hold the gate idle."
)


def checked_command(remote: list[str]) -> list[str]:
    """The command after `--`, or a refusal. `main` calls this before it waits on the gate."""
    forwarded = forwarded_command(remote)
    if not forwarded:
        raise HarnessError(
            "run-synced needs a command to run after `--`\n"
            "next: tools/do_vm.py run-synced -- <command>"
        )
    return forwarded


def cmd_run_synced(args: argparse.Namespace) -> int:
    forwarded = checked_command(args.remote)
    identity_path = args.identity[0] if args.identity else None
    # The gate is held by `main` for this whole call: the load, the sync and the command share it.
    identity = load_identity(identity_path, home=args.home)
    droplet = single_droplet(args.doctl)
    known_hosts = known_hosts_for(args.root, droplet)
    report_load(droplet, known_hosts, identity)
    sync_tree(args, identity_path=identity_path)
    code = run_inherited(owner_command_argv(droplet, known_hosts, identity, forwarded))
    # After the command: its exit status is returned whatever the reap reports.
    reap_at_hold_end(droplet, known_hosts, identity)
    return code
