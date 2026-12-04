"""The `doctl` wrapper and the droplet/volume lifecycle it drives."""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any
from do_vm.config import (
    TAG,
    IMAGE_SLUG,
    VOLUME_USD_PER_GIB_MONTH,
    DETACH_TIMEOUT_SECONDS,
    DROPLET_DELETE_TIMEOUT_SECONDS,
    HarnessError,
    Droplet,
    Volume,
    Size,
    ProvisionConfig,
)
from do_vm.proc import (
    run_process,
    json_list,
    doctl_slug,
    optional_int,
    str_set,
    int_set,
    str_tuple,
    wait_until,
    at_most_one,
    exactly_one,
)
from do_vm.render_host import cloud_init
from do_vm.ssh import known_hosts_for


class Doctl:
    """Thin checked wrapper around the authenticated local `doctl` CLI."""

    def json(self, *args: str) -> Any:
        result = run_process(["doctl", *args, "--output", "json"])
        try:
            return json.loads(result.stdout)
        except json.JSONDecodeError as error:
            raise HarnessError(
                f"doctl returned invalid JSON for `{' '.join(args)}`: {error}"
            ) from error

    def tagged_droplets(self) -> list[Droplet]:
        raw = json_list(
            self.json("compute", "droplet", "list", "--tag-name", TAG), "droplet list"
        )
        droplets: list[Droplet] = []
        for item in raw:
            if not isinstance(item, dict) or not isinstance(item.get("id"), int):
                raise HarnessError(f"doctl droplet list entry is malformed: {item!r}")
            ip = _public_ipv4(item)
            if ip is None:
                raise HarnessError(
                    f"tagged droplet {item.get('id')} has no public IPv4 address"
                )
            droplets.append(
                Droplet(
                    id=item["id"],
                    name=str(item.get("name", TAG)),
                    region=doctl_slug(item.get("region")),
                    size=doctl_slug(item.get("size")),
                    ip=ip,
                    volume_ids=_volume_ids(item),
                )
            )
        return droplets

    def tagged_volumes(self) -> list[Volume]:
        raw = json_list(self.json("compute", "volume", "list"), "volume list")
        volumes: list[Volume] = []
        for item in raw:
            if not isinstance(item, dict):
                raise HarnessError(f"doctl volume list entry is malformed: {item!r}")
            tags = item.get("tags", [])
            if not isinstance(tags, list) or not all(
                isinstance(tag, str) for tag in tags
            ):
                raise HarnessError(
                    f"doctl volume {item.get('id')!r} returned malformed tags: {tags!r}"
                )
            if TAG not in tags:
                continue
            volume_id = item.get("id")
            if not isinstance(volume_id, str):
                raise HarnessError(
                    f"tagged volume has no string id: {item.get('id')!r}"
                )
            volumes.append(
                Volume(
                    id=volume_id,
                    name=str(item.get("name", TAG)),
                    region=doctl_slug(item.get("region")),
                    size_gb=int(item.get("size_gigabytes", 0)),
                    droplet_ids=int_set(item.get("droplet_ids", []), "droplet_ids"),
                )
            )
        return volumes

    def regions(self) -> list[str]:
        raw = json_list(self.json("compute", "region", "list"), "region list")
        regions: list[str] = []
        for item in raw:
            if not isinstance(item, dict):
                raise HarnessError(f"doctl region list entry is malformed: {item!r}")
            if item.get("available", True) is True:
                regions.append(doctl_slug(item))
        return sorted(regions)

    def size(self, slug: str) -> Size | None:
        raw = json_list(self.json("compute", "size", "list"), "size list")
        for item in raw:
            if not isinstance(item, dict):
                raise HarnessError(f"doctl size list entry is malformed: {item!r}")
            if item.get("slug") == slug:
                price = item.get("price_monthly")
                return Size(
                    slug=slug,
                    vcpus=optional_int(item.get("vcpus")),
                    memory_mib=optional_int(item.get("memory")),
                    disk_gib=optional_int(item.get("disk")),
                    price_monthly=float(price)
                    if isinstance(price, (int, float))
                    else None,
                    regions=str_tuple(item.get("regions", []), "regions"),
                )
        return None

    def ssh_keys(self) -> list[dict[str, Any]]:
        raw = json_list(self.json("compute", "ssh-key", "list"), "ssh-key list")
        keys: list[dict[str, Any]] = []
        for item in raw:
            if not isinstance(item, dict) or item.get("id") is None:
                raise HarnessError(f"doctl ssh-key list entry is malformed: {item!r}")
            keys.append(item)
        return keys


def _public_ipv4(item: dict[str, Any]) -> str | None:
    networks = item.get("networks")
    if not isinstance(networks, dict):
        return None
    addresses = networks.get("v4", [])
    if not isinstance(addresses, list):
        raise HarnessError(
            f"doctl droplet {item.get('id')} returned malformed networks.v4: {addresses!r}"
        )
    for address in addresses:
        if not isinstance(address, dict):
            raise HarnessError(
                f"doctl droplet {item.get('id')} returned malformed networks.v4 entry: {address!r}"
            )
        if address.get("type") == "public":
            ip = address.get("ip_address")
            if not isinstance(ip, str) or not ip:
                raise HarnessError(
                    f"doctl droplet {item.get('id')} returned a public IPv4 entry without an address"
                )
            return ip
    return None


def _volume_ids(item: dict[str, Any]) -> frozenset[str]:
    return str_set(item.get("volume_ids", []), "volume_ids")


def single_droplet(doctl: Doctl) -> Droplet:
    droplet = at_most_one("droplet", doctl.tagged_droplets())
    if droplet is None:
        raise HarnessError(f"no droplet tagged {TAG}; run `tools/do_vm.py up`")
    return droplet


def cost_line(size: Size, region: str, volume_gb: int) -> str:
    if size.price_monthly is None:
        raise HarnessError(
            f"doctl reports no monthly price for size '{size.slug}'; refusing to create a "
            "droplet whose cost cannot be shown"
        )
    volume_cost = VOLUME_USD_PER_GIB_MONTH * volume_gb
    volume = f"${volume_cost:.2f}/month volume ({volume_gb} GiB, estimate)"
    droplet = f"${size.price_monthly:.2f}/month droplet ({size.slug}, {region})"
    total = f"${size.price_monthly + volume_cost:.2f}/month (estimate)"
    return f"{droplet} + {volume} = {total}"


def create_volume(doctl: Doctl, region: str, volume_gb: int) -> Volume:
    run_process(
        [
            "doctl",
            "compute",
            "volume",
            "create",
            TAG,
            "--region",
            region,
            "--size",
            f"{volume_gb}GiB",
            "--desc",
            "Slipfork dev VM Btrfs volume (disposable; tools/do_vm.py down --delete-volume)",
            "--tag",
            TAG,
        ]
    )
    volumes = doctl.tagged_volumes()
    return exactly_one("volume", volumes)


def create_droplet(
    doctl: Doctl,
    region: str,
    size: str,
    key_id: str,
    volume: Volume,
    *,
    allow_format: bool,
) -> Droplet:
    run_process(
        [
            "doctl",
            "compute",
            "droplet",
            "create",
            TAG,
            "--image",
            IMAGE_SLUG,
            "--size",
            size,
            "--region",
            region,
            "--ssh-keys",
            key_id,
            "--tag-name",
            TAG,
            "--volumes",
            volume.id,
            "--user-data",
            cloud_init(ProvisionConfig(allow_format=allow_format)),
            "--wait",
            "--wait-timeout",
            "10m",
        ]
    )
    droplets = doctl.tagged_droplets()
    return exactly_one("droplet", droplets)


def attach_volume(droplet: Droplet, volume: Volume) -> None:
    run_process(
        [
            "doctl",
            "compute",
            "volume-action",
            "attach",
            volume.id,
            str(droplet.id),
            "--wait",
            "--wait-timeout",
            "10m",
        ]
    )


def _wait_volume_detached(doctl: Doctl, volume_id: str) -> None:
    def probe() -> bool | None:
        current = next(
            (item for item in doctl.tagged_volumes() if item.id == volume_id), None
        )
        if current is None:
            raise HarnessError(f"volume {volume_id} disappeared while detaching")
        return True if not current.droplet_ids else None

    def on_timeout() -> HarnessError:
        current = next(
            (item for item in doctl.tagged_volumes() if item.id == volume_id), None
        )
        attached = (
            ", ".join(str(item) for item in sorted(current.droplet_ids))
            if current is not None
            else "unknown"
        )
        return HarnessError(
            f"volume {volume_id} is still attached to {attached} after "
            f"{DETACH_TIMEOUT_SECONDS // 60} minutes; refusing to destroy the droplet"
        )

    wait_until(probe, timeout_seconds=DETACH_TIMEOUT_SECONDS, on_timeout=on_timeout)


def _wait_no_tagged_droplet(doctl: Doctl) -> None:
    wait_until(
        lambda: True if not doctl.tagged_droplets() else None,
        timeout_seconds=DROPLET_DELETE_TIMEOUT_SECONDS,
        on_timeout=lambda: HarnessError(
            f"a droplet tagged {TAG} survived deletion; run `tools/do_vm.py status`"
        ),
    )


def recreate_droplet(
    doctl: Doctl,
    droplet: Droplet,
    volume: Volume,
    size: str,
    key_id: str,
    root: Path,
    *,
    allow_format: bool,
) -> Droplet:
    print(
        f"recreate droplet {droplet.id}: the identity cannot open it; volume {volume.id} is "
        "preserved and the droplet is replaced"
    )
    if volume.id in droplet.volume_ids:
        print(f"detach   volume {volume.id} from droplet {droplet.id}")
        run_process(
            [
                "doctl",
                "compute",
                "volume-action",
                "detach",
                volume.id,
                str(droplet.id),
                "--wait",
                "--wait-timeout",
                "10m",
            ]
        )
        _wait_volume_detached(doctl, volume.id)
    run_process(["doctl", "compute", "droplet", "delete", str(droplet.id), "--force"])
    known_hosts_for(root, droplet).unlink(missing_ok=True)
    _wait_no_tagged_droplet(doctl)
    return create_droplet(
        doctl, droplet.region, size, key_id, volume, allow_format=allow_format
    )


def resolve_size(doctl: Doctl, slug: str, region: str) -> Size:
    size = doctl.size(slug)
    if size is None:
        raise HarnessError(
            f"size '{slug}' is not offered; run `doctl compute size list`"
        )
    if size.regions and region not in size.regions:
        raise HarnessError(
            f"size '{slug}' is not offered in region '{region}'; offered in: "
            + ", ".join(size.regions)
        )
    return size
