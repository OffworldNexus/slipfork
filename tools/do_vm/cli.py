"""The argparse surface and `main` entry point for `tools/do_vm.py`."""

from __future__ import annotations

import argparse
import sys
from pathlib import Path
from do_vm.config import (
    DEFAULT_REGION,
    DEFAULT_SIZE,
    DEFAULT_VOLUME_GB,
    HarnessError,
    ProvisioningError,
)
from do_vm.doctl import Doctl
from do_vm.down import cmd_down
from do_vm.identity import default_identity_path
from do_vm.proc import repo_root
from do_vm.reap import REAP_DESCRIPTION, cmd_reap, non_negative_int
from do_vm.reap_script import DEFAULT_MAX_ENTRIES, DEFAULT_OLDER_THAN_HOURS
from do_vm.status import cmd_status, cmd_ssh
from do_vm.suite import cmd_test
from do_vm.sync import cmd_sync
from do_vm.up import cmd_up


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
        epilog="See specs/03-under-the-hood.md.",
    )
    commands = parser.add_subparsers(dest="command", required=True, metavar="command")

    up = commands.add_parser(
        "up", help="create or reconcile the tagged droplet + Btrfs volume"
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
    up.set_defaults(handler=cmd_up)

    status = commands.add_parser(
        "status", help="report tagged droplet and volume state"
    )
    _add_identity(status, home=home)
    status.set_defaults(handler=cmd_status)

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
    sync.set_defaults(handler=cmd_sync)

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
    test.set_defaults(handler=cmd_test)

    ssh = commands.add_parser("ssh", help="open an interactive root SSH session")
    _add_identity(ssh, home=home)
    ssh.add_argument(
        "remote",
        nargs=argparse.REMAINDER,
        metavar="-- <remote command>",
        help="run this command in the owner envelope instead of an interactive shell",
    )
    ssh.set_defaults(handler=cmd_ssh)

    down = commands.add_parser(
        "down", help="destroy the tagged droplet (keeps the volume by default)"
    )
    down.add_argument(
        "--yes", action="store_true", help="skip the destructive confirmation prompt"
    )
    down.add_argument(
        "--delete-volume",
        action="store_true",
        help="also destroy the tagged Btrfs volume and its worlds",
    )
    down.set_defaults(handler=cmd_down)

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
    reap.set_defaults(handler=cmd_reap)
    return parser


def main(argv: list[str] | None = None) -> int:
    home = Path.home()
    args = build_parser(home).parse_args(argv)
    try:
        args.doctl = Doctl()
        args.root = repo_root()
        args.home = home
        return int(args.handler(args))
    except ProvisioningError as error:
        print(f"error: {error}", file=sys.stderr)
        return error.returncode
    except HarnessError as error:
        print(f"error: {error}", file=sys.stderr)
        return 2
