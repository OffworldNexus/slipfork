"""`do_vm.py sync`'s demo seed: refresh `/home/slipfork/demo` from the tracked template."""

from __future__ import annotations

from pathlib import Path
from do_vm.config import Droplet, Identity
from do_vm.render_lab import render_demo_seed
from do_vm.ssh import run_remote_script, step_failed


def seed_demo(
    droplet: Droplet, known_hosts: Path, identity: Identity, rev: str
) -> None:
    """Refresh `/home/slipfork/demo` from the tracked template (`render_demo_seed`)."""
    step_failed(
        "demo seeding",
        run_remote_script(
            droplet, known_hosts, identity, "demo-seed", render_demo_seed(rev=rev)
        ),
        droplet,
        known_hosts,
    )
