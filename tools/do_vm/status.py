"""`do_vm.py status` and `ssh`: read-only inspection and shell access to the droplet."""

from __future__ import annotations

import argparse
from do_vm.config import TAG
from do_vm.doctl import single_droplet
from do_vm.identity import load_identity, print_fingerprints
from do_vm.proc import run_inherited
from do_vm.ssh import (
    forwarded_command,
    known_hosts_for,
    owner_command_argv,
    owner_shell_envelope,
    ssh_argv,
)


def cmd_status(args: argparse.Namespace) -> int:
    root = args.root
    identity = load_identity(
        args.identity[0] if args.identity else None, home=args.home
    )
    doctl = args.doctl
    droplets = doctl.tagged_droplets()
    volumes = doctl.tagged_volumes()
    if not droplets:
        print(f"droplet  none (tag {TAG})")
    for droplet in droplets:
        print(
            f"droplet  {droplet.name}  id={droplet.id}  region={droplet.region}  "
            f"size={droplet.size}  ip={droplet.ip}"
        )
    if not volumes:
        print(f"volume   none (tag {TAG})")
    for volume in volumes:
        print(
            f"volume   {volume.name}  id={volume.id}  region={volume.region}  "
            f"{volume.size_gb} GiB"
        )
    for droplet in droplets:
        print_fingerprints(droplet, known_hosts_for(root, droplet), identity)
    if len(droplets) == 1:
        print(f"ssh      ssh -i {identity.path} root@{droplets[0].ip}")
        print("sync     tools/do_vm.py sync")
        print("down     tools/do_vm.py down --yes")
    return 0


def cmd_ssh(args: argparse.Namespace) -> int:
    root = args.root
    identity = load_identity(
        args.identity[0] if args.identity else None, home=args.home
    )
    droplet = single_droplet(args.doctl)
    forwarded = forwarded_command(args.remote)
    known_hosts = known_hosts_for(root, droplet)
    if forwarded:
        argv = owner_command_argv(droplet, known_hosts, identity, forwarded)
    else:
        argv = ssh_argv(
            droplet,
            known_hosts,
            identity,
            owner_shell_envelope(),
            batch=False,
            tty=True,
        )
    # Not exec: the caller's VM gate must stay held until this ssh session ends.
    return run_inherited(argv)
