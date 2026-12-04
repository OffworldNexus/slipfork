"""`do_vm.py up`: provision a droplet, volume and product, then wait for ready."""

from __future__ import annotations

import argparse
import sys
from pathlib import Path
from do_vm.config import (
    TAG,
    IMAGE_SLUG,
    MIN_VOLUME_GB,
    READY_TIMEOUT_SECONDS,
    COLD_BOOT_GRACE_SECONDS,
    STATE_DIR,
    MOUNT_OPTIONS,
    MARKER,
    HarnessError,
    ProvisioningError,
    Droplet,
    Volume,
    Identity,
    ProvisionConfig,
)
from do_vm.doctl import (
    cost_line,
    create_volume,
    create_droplet,
    attach_volume,
    recreate_droplet,
    resolve_size,
)
from do_vm.identity import (
    load_identity,
    ensure_account_key,
    read_authorized_keys,
    authorized_keys_blob,
    install_authorized_keys,
    print_fingerprints,
)
from do_vm.proc import process_detail, run_process, confirm_prompt, at_most_one
from do_vm.render_host import render_provision_script
from do_vm.ssh import (
    known_hosts_for,
    ssh_argv,
    is_auth_failure,
    is_host_key_failure,
    raise_on_host_key,
    transport_failure,
    ready_probe,
    poll_or_raise,
    wait_ssh,
)


def _cloud_init_running(
    droplet: Droplet, known_hosts: Path, identity: Identity
) -> bool:
    probe = run_process(
        ssh_argv(droplet, known_hosts, identity, "cloud-init status"), check=False
    )
    return probe.returncode == 0 and "status: running" in (probe.stdout or "")


def _provision(
    droplet: Droplet,
    known_hosts: Path,
    identity: Identity,
    *,
    allow_format: bool,
) -> None:
    probe = run_process(
        ssh_argv(droplet, known_hosts, identity, "bash -s"),
        input_text=render_provision_script(ProvisionConfig(allow_format=allow_format)),
        check=False,
    )
    if probe.returncode != 0:
        detail = process_detail(probe)
        if (
            probe.returncode == 255
            or is_host_key_failure(detail)
            or is_auth_failure(detail)
        ):
            transport_failure(probe, droplet, known_hosts)
        raise ProvisioningError(
            f"provisioning on {droplet.ip} failed ({probe.returncode}): {detail}",
            probe.returncode,
        )
    for line in (probe.stdout or "").splitlines():
        if line.startswith("slipfork: "):
            print(line)


def _wait_ready(root: Path, droplet: Droplet, identity: Identity) -> None:
    known_hosts = known_hosts_for(root, droplet)

    def on_timeout(detail: str) -> str:
        print(
            f"error: cloud-init did not write {MARKER} within "
            f"{READY_TIMEOUT_SECONDS // 60} minutes; last cloud-init output:",
            file=sys.stderr,
        )
        for remote in (
            "tail -n 100 /var/log/cloud-init-output.log",
            "journalctl -u cloud-init --no-pager -n 80",
        ):
            logs = run_process(ssh_argv(droplet, known_hosts, identity, remote), check=False)
            print(f"$ ssh root@{droplet.ip} {remote}", file=sys.stderr)
            print((logs.stdout or "") + (logs.stderr or ""), file=sys.stderr)
        return (
            f"cloud-init provisioning on {droplet.ip} did not finish; last probe: "
            f"{detail}; inspect the log above; "
            "run `tools/do_vm.py down --yes` to stop billing now"
        )

    poll_or_raise(
        lambda: ready_probe(droplet, known_hosts, identity),
        droplet=droplet,
        known_hosts=known_hosts,
        timeout_seconds=READY_TIMEOUT_SECONDS,
        auth_grace_seconds=COLD_BOOT_GRACE_SECONDS,
        message=on_timeout,
    )


def _print_summary(
    droplet: Droplet, volume: Volume, cost: str, identity: Identity
) -> None:
    print(
        f"droplet  {droplet.name}  id={droplet.id}  region={droplet.region}  ip={droplet.ip}"
    )
    print(
        f"volume   {volume.name}  id={volume.id}  region={volume.region}  "
        f"{volume.size_gb} GiB"
    )
    print(f"btrfs    {STATE_DIR} mounted with {MOUNT_OPTIONS}; marker {MARKER}")
    print(f"identity {identity.path}")
    print(f"ssh      ssh -i {identity.path} root@{droplet.ip}")
    print(f"cost     {cost}")
    print("next     tools/do_vm.py sync && tools/do_vm.py test")
    print(
        "down     tools/do_vm.py down --yes   "
        "(keeps the volume; add --delete-volume to drop it)"
    )


def cmd_up(args: argparse.Namespace) -> int:
    if args.volume_gb < MIN_VOLUME_GB:
        raise HarnessError(f"--volume-gb must be at least {MIN_VOLUME_GB}")
    root = args.root
    bootstrap = load_identity(None, materialize=True, home=args.home)
    additions = [load_identity(item, home=args.home) for item in args.identity]
    extra_chunks = read_authorized_keys(args.authorized_key)
    doctl = args.doctl
    droplets = doctl.tagged_droplets()
    volumes = doctl.tagged_volumes()
    droplet = at_most_one("droplet", droplets)
    volume = at_most_one("volume", volumes)

    for label, existing in (("droplet", droplet), ("volume", volume)):
        if existing is not None and existing.region != args.region:
            raise HarnessError(
                f"tagged {label} {existing.id} is in {existing.region}, not {args.region}; "
                "run `tools/do_vm.py down --yes` before changing regions"
            )
    if args.region not in (regions := doctl.regions()):
        raise HarnessError(
            f"region '{args.region}' is not available; available regions: "
            + ", ".join(regions)
        )

    size = resolve_size(
        doctl, droplet.size if droplet is not None else args.size, args.region
    )
    volume_gb = volume.size_gb if volume is not None else args.volume_gb
    cost = cost_line(size, args.region, volume_gb)

    need_droplet = droplet is None
    need_volume = volume is None
    already_attached = (
        droplet is not None and volume is not None and volume.id in droplet.volume_ids
    )
    need_attach = droplet is not None and volume is not None and not already_attached
    recreate = False
    if droplet is not None:
        known_hosts = known_hosts_for(root, droplet)
        probe = ready_probe(droplet, known_hosts, bootstrap)
        if probe.returncode != 0:
            raise_on_host_key(probe, droplet, known_hosts)
            recreate = is_auth_failure(process_detail(probe))

    if droplet is not None or volume is not None:
        print(
            "note: existing tagged droplet/volume win; --size and --volume-gb apply only "
            "to newly created resources"
        )
    if recreate:
        print(
            f"note: identity {bootstrap.path} cannot open droplet {droplet.id}; `up` will "
            "detach the volume, destroy the droplet, and recreate it on the same volume"
        )
    elif droplet is not None and not need_volume and not need_attach:
        print(f"reusing droplet {droplet.id} ({droplet.ip}) and volume {volume.id}")
    elif droplet is not None and not need_volume:
        print(
            f"reusing droplet {droplet.id} ({droplet.ip}) and volume {volume.id}; "
            "the volume is not attached"
        )
    else:
        print(f"region   {args.region}")
        print(
            f"size     {size.slug} ({size.vcpus or '?'} vCPU, "
            f"{size.memory_mib or '?'} MiB RAM, {size.disk_gib or '?'} GiB SSD)"
        )
        if need_volume:
            print(f"volume   create {args.volume_gb} GiB, tag {TAG}")
        else:
            if volume is None:
                raise HarnessError("volume reuse branch lost its tagged volume")
            print(f"volume   reuse {volume.id} ({volume.size_gb} GiB)")
        if need_droplet:
            print(f"image    {IMAGE_SLUG}")
            print(f"key      bootstrap identity {bootstrap.path}")
        print(f"cost     {cost}")
        print("down     tools/do_vm.py down --yes")

    if need_droplet or need_volume or need_attach or recreate:
        action = (
            "destroy and recreate the tagged droplet on its volume"
            if recreate
            else "create/attach the missing tagged resources"
        )
        confirm_prompt(f"{action} in {args.region} for this cost?", args.yes)

    key_id = ensure_account_key(doctl, bootstrap)
    allow_format = args.format_blank

    created_droplet = False
    created_volume = False
    attached_volume = False
    try:
        if need_volume:
            volume = create_volume(doctl, args.region, args.volume_gb)
            created_volume = True
            # A volume this invocation created cannot hold foreign data.
            allow_format = True
        if volume is None:
            raise HarnessError("no tagged volume available after create/reuse")
        if recreate:
            if droplet is None:
                raise HarnessError("recreate branch lost its tagged droplet")
            droplet = recreate_droplet(
                doctl,
                droplet,
                volume,
                size.slug,
                key_id,
                root,
                allow_format=allow_format,
            )
            created_droplet = True
        elif need_droplet:
            droplet = create_droplet(
                doctl,
                args.region,
                size.slug,
                key_id,
                volume,
                allow_format=allow_format,
            )
            created_droplet = True
        elif not already_attached:
            attach_volume(droplet, volume)
            attached_volume = True
    except HarnessError as error:
        raise HarnessError(
            f"{error}\nnote: a partially created tagged resource may exist; "
            "run `tools/do_vm.py status` and `tools/do_vm.py down --yes` to clean up"
        ) from error

    if droplet is None:
        raise HarnessError("no tagged droplet available after create/reuse")
    known_hosts = known_hosts_for(root, droplet)
    if not created_droplet:
        probe = ready_probe(droplet, known_hosts, bootstrap)
        if probe.returncode != 0:
            raise_on_host_key(probe, droplet, known_hosts)
            if is_auth_failure(process_detail(probe)):
                transport_failure(probe, droplet, known_hosts)
            if (created_volume or attached_volume) or not _cloud_init_running(
                droplet, known_hosts, bootstrap
            ):
                wait_ssh(droplet, known_hosts, bootstrap)
                _provision(droplet, known_hosts, bootstrap, allow_format=allow_format)
    _wait_ready(root, droplet, bootstrap)

    blob = authorized_keys_blob(bootstrap, additions, extra_chunks)
    try:
        install_authorized_keys(blob, droplet, known_hosts, bootstrap)
    except HarnessError as error:
        raise HarnessError(
            f"{error}\nrun `tools/do_vm.py down --yes` to stop billing now"
        ) from error
    _print_summary(droplet, volume, cost, bootstrap)
    try:
        print_fingerprints(droplet, known_hosts, bootstrap)
    except HarnessError as error:
        raise HarnessError(
            f"{error}\nrun `tools/do_vm.py down --yes` to stop billing now"
        ) from error
    return 0
