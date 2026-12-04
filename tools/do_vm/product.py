"""Product binaries: `cargo metadata` names, build and install onto the VM."""

from __future__ import annotations

import json
import shlex
from pathlib import Path
from do_vm.config import (
    PRODUCT_BUILD_PACKAGES,
    PRODUCT_BINARIES,
    BUILD_PROFILE,
    PRODUCT_METADATA,
    PROFILE_BIN_PROFILES,
    HarnessError,
    Droplet,
    Identity,
)
from do_vm.proc import process_detail, run_process
from do_vm.render_host import render_product_install
from do_vm.ssh import ssh_argv, run_remote_script, step_failed, suite_command


def parse_product_binaries(metadata_text: str) -> list[str]:
    """The sorted binary target names of [`PRODUCT_BUILD_PACKAGES`], from `cargo metadata`."""
    try:
        data = json.loads(metadata_text)
    except json.JSONDecodeError as error:
        raise HarnessError(f"cargo metadata did not emit JSON: {error}") from error
    packages = data.get("packages") if isinstance(data, dict) else None
    if not isinstance(packages, list):
        raise HarnessError("cargo metadata returned no `packages` list")
    names: list[str] = []
    for package in packages:
        if not isinstance(package, dict):
            raise HarnessError(
                f"cargo metadata package entry is malformed: {package!r}"
            )
        if package.get("name") not in PRODUCT_BUILD_PACKAGES:
            continue
        targets = package.get("targets")
        if not isinstance(targets, list):
            raise HarnessError(
                f"cargo metadata package {package.get('name')!r} has no `targets` list"
            )
        for target in targets:
            if not isinstance(target, dict):
                raise HarnessError(
                    f"cargo metadata target entry is malformed: {target!r}"
                )
            kind = target.get("kind")
            name = target.get("name")
            if isinstance(kind, list) and "bin" in kind and isinstance(name, str):
                names.append(name)
    if not names:
        raise HarnessError(
            "cargo metadata listed no binary targets for "
            + ", ".join(PRODUCT_BUILD_PACKAGES)
        )
    return sorted(names)


def product_build_command(binaries: list[str], profile: str) -> str:
    """One `cargo build` for exactly `binaries` in `profile`, from the metadata-derived list."""
    if profile not in PROFILE_BIN_PROFILES:
        raise HarnessError(
            f"unsupported product build profile '{profile}'; "
            f"expected one of {', '.join(PROFILE_BIN_PROFILES)}"
        )
    flags = " --release" if profile == "release" else ""
    packages = " ".join(f"-p {package}" for package in PRODUCT_BUILD_PACKAGES)
    targets = " ".join(f"--bin {shlex.quote(binary)}" for binary in binaries)
    return f"cargo build{flags} {packages} {targets}"


def build_product(droplet: Droplet, known_hosts: Path, identity: Identity) -> None:
    """Build the product binaries in `BUILD_PROFILE`, derived from `cargo metadata`."""
    metadata = run_process(
        ssh_argv(droplet, known_hosts, identity, suite_command(PRODUCT_METADATA)),
        check=False,
    )
    if metadata.returncode != 0:
        raise HarnessError(
            f"cargo metadata on {droplet.ip} failed ({metadata.returncode}): "
            f"{process_detail(metadata)}"
        )
    binaries = parse_product_binaries(metadata.stdout)
    missing = [binary for binary in PRODUCT_BINARIES if binary not in binaries]
    unexpected = [binary for binary in binaries if binary not in PRODUCT_BINARIES]
    if missing or unexpected:
        raise HarnessError(
            "cargo metadata disagrees with the shipped binary set: missing "
            f"[{', '.join(missing)}], unexpected [{', '.join(unexpected)}]"
        )
    build = run_process(
        ssh_argv(
            droplet,
            known_hosts,
            identity,
            suite_command(product_build_command(binaries, BUILD_PROFILE)),
        ),
        check=False,
    )
    step_failed("product build", build, droplet, known_hosts)


def install_product(droplet: Droplet, known_hosts: Path, identity: Identity) -> None:
    """Install the product binaries, then hand `:80` to `slipfork daemon install` if it exists."""
    step_failed(
        "product install",
        run_remote_script(
            droplet, known_hosts, identity, "product-install", render_product_install()
        ),
        droplet,
        known_hosts,
    )


def parse_cargo_version(output: str) -> tuple[int, ...]:
    for token in output.split():
        parts = token.split(".")
        if len(parts) == 3 and all(part.isdigit() for part in parts):
            return tuple(int(part) for part in parts)
    raise HarnessError(f"cannot parse a cargo version from: {output.strip()!r}")
