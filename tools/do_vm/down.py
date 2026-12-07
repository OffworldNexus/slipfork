"""`do_vm.py down`: tear the droplet down and optionally its volume."""

from __future__ import annotations

import argparse
from do_vm.config import TAG, DOWN_POLL_TIMEOUT_SECONDS, HarnessError
from do_vm.proc import run_process, wait_until, confirm_prompt
from do_vm.ssh import known_hosts_for


def cmd_down(args: argparse.Namespace) -> int:
    root = args.root
    doctl = args.doctl
    droplets = doctl.tagged_droplets()
    volumes = doctl.tagged_volumes()
    if not droplets and not volumes:
        print(f"nothing to destroy: no resources tagged {TAG}")
        return 0
    print(
        f"destroying {len(droplets)} droplet(s) tagged {TAG} and "
        f"{len(volumes) if args.delete_volume else 0} volume(s):"
    )
    for droplet in droplets:
        print(f"  droplet {droplet.name} id={droplet.id} ip={droplet.ip}")
    if args.delete_volume:
        for volume in volumes:
            print(f"  volume  {volume.name} id={volume.id} {volume.size_gb} GiB")
    else:
        for volume in volumes:
            print(
                f"  volume  {volume.name} id={volume.id} {volume.size_gb} GiB (kept; "
                "pass --delete-volume to destroy it)"
            )
    confirm_prompt("destroy these tagged resources permanently?", args.yes)
    for droplet in droplets:
        run_process(["doctl", "compute", "droplet", "delete", str(droplet.id), "--force"])
        known_hosts_for(root, droplet).unlink(missing_ok=True)
    if args.delete_volume:
        for volume in volumes:
            run_process(["doctl", "compute", "volume", "delete", volume.id, "--force"])

    def probe() -> bool | None:
        remaining_droplets = doctl.tagged_droplets()
        remaining_volumes = doctl.tagged_volumes() if args.delete_volume else []
        return True if not remaining_droplets and not remaining_volumes else None

    def on_timeout() -> HarnessError:
        remaining_droplets = doctl.tagged_droplets()
        remaining_volumes = doctl.tagged_volumes() if args.delete_volume else []
        survivors = [
            *(f"droplet {item.id}" for item in remaining_droplets),
            *(f"volume {item.id}" for item in remaining_volumes),
        ]
        return HarnessError(
            f"resources tagged {TAG} survived deletion after "
            f"{DOWN_POLL_TIMEOUT_SECONDS} seconds: {', '.join(survivors)}"
        )

    wait_until(probe, timeout_seconds=DOWN_POLL_TIMEOUT_SECONDS, on_timeout=on_timeout)
    print(
        f"destroyed {len(droplets)} droplet(s) and "
        f"{len(volumes) if args.delete_volume else 0} volume(s)"
    )
    if not args.delete_volume and volumes:
        print(
            f"volume   kept {len(volumes)} tagged volume(s); they still bill until "
            "`tools/do_vm.py down --yes --delete-volume`"
        )
    return 0
