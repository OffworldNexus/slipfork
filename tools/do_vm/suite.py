"""`do_vm.py test`: the live suites, the end-of-run reap, and the unit check."""

from __future__ import annotations

import argparse
import os
import re
import shlex
import subprocess
import sys
from pathlib import Path
from do_vm.config import (
    REMOTE_HOME,
    REMOTE_TREE,
    MARKER,
    RUST_MIN_VERSION,
    LIVE_SUITES_TARGET,
    HarnessError,
    Droplet,
    Identity,
)
from do_vm.doctl import single_droplet
from do_vm.identity import load_identity
from do_vm.proc import process_detail, run_process
from do_vm.product import build_product, install_product, parse_cargo_version
from do_vm.render_lab import render_daemon_reap, render_store_reset
from do_vm.render_toolchain import render_toolchain_install
from do_vm.ssh import (
    known_hosts_for,
    ssh_argv,
    transport_failure,
    ready_probe,
    run_remote_script,
    step_failed,
    suite_command,
)
from do_vm.units import render_user_unit_active


def finish_run(
    droplet: Droplet, known_hosts: Path, identity: Identity, failed_rc: int
) -> int:
    """End every run clean: no lab daemon left, and the user unit active; a suite's code wins.

    On a passing run either check failing is a harness failure. On a failed suite both checks still
    run and print their own lines, and the suite's exit code is returned.
    """
    reap = run_remote_script(
        droplet,
        known_hosts,
        identity,
        "daemon-reap-end",
        render_daemon_reap(end_of_run=True),
    )
    unit = run_remote_script(
        droplet,
        known_hosts,
        identity,
        "unit-active-test",
        render_user_unit_active("test"),
    )
    if failed_rc == 0:
        step_failed("lab daemon check", reap, droplet, known_hosts)
        step_failed("slipfork.service after test", unit, droplet, known_hosts)
        return 0
    for result in (reap, unit):
        for line in (result.stdout or "").splitlines():
            print(line)
        if result.returncode != 0:
            print(
                (result.stderr or "").strip() or process_detail(result), file=sys.stderr
            )
    return failed_rc


def live_suite_args(package: str, test: str) -> list[str]:
    """The `cargo test` arguments that run one live suite: its feature, its test, one thread."""
    return [
        "-p",
        package,
        "--features",
        f"{package}/live",
        "--test",
        test,
        "--",
        "--test-threads=1",
    ]


def cargo_command(cargo_args: list[str]) -> str:
    """The `cargo test` line for one suite run on the VM, every argument shell-quoted."""
    return " ".join(["cargo", "test", *(shlex.quote(arg) for arg in cargo_args)])


def run_suite_command(
    droplet: Droplet, known_hosts: Path, identity: Identity, command: str
) -> subprocess.CompletedProcess[str]:
    """Stream one `cargo test` line on the VM as the suite user.

    The suite's own exit status is the result. An ssh transport failure (255) is a harness error,
    not a failed suite run.
    """
    result = run_process(
        ssh_argv(droplet, known_hosts, identity, suite_command(command)),
        capture=False,
        check=False,
    )
    if result.returncode == 255:
        transport_failure(result, droplet, known_hosts)
    return result


# One `<package>/<test>` per printed line, nothing else: any stray make output is a failure.
_LIVE_SUITE_LINE = re.compile(r"([A-Za-z0-9_-]+)/([A-Za-z0-9_-]+)")

# Make's recursion state. Under a parent make, `MAKEFLAGS` carries `w` (print-directory) and
# `make -C` then prints `make[N]: Entering directory ...` on stdout, which is not a suite.
_MAKE_RECURSION_VARS = frozenset({"MAKEFLAGS", "MAKELEVEL", "MFLAGS", "MAKEOVERRIDES"})


def _top_level_make_env() -> dict[str, str]:
    """The caller's environment without make's recursion state: the query is a top-level make."""
    return {
        name: value
        for name, value in os.environ.items()
        if name not in _MAKE_RECURSION_VARS
    }


def read_live_suites(root: Path) -> list[tuple[str, str]]:
    """The `(cargo package, integration test)` pairs of the Makefile's `LIVE_SUITES`, in order."""
    result = subprocess.run(
        ["make", "--no-print-directory", "-s", "-C", str(root), LIVE_SUITES_TARGET],
        capture_output=True,
        text=True,
        check=False,
        env=_top_level_make_env(),
    )
    if result.returncode != 0:
        detail = (result.stderr or result.stdout).strip() or "no output"
        raise HarnessError(
            f"`make {LIVE_SUITES_TARGET}` failed ({result.returncode}): {detail}; "
            "next: fix LIVE_SUITES in the Makefile"
        )
    suites: list[tuple[str, str]] = []
    for line in result.stdout.splitlines():
        match = _LIVE_SUITE_LINE.fullmatch(line)
        if match is None:
            raise HarnessError(
                f"`make {LIVE_SUITES_TARGET}` printed {line!r}, not <package>/<test>; "
                "next: fix LIVE_SUITES in the Makefile"
            )
        suites.append((match.group(1), match.group(2)))
    if not suites:
        raise HarnessError(
            "LIVE_SUITES lists no suites; next: fix LIVE_SUITES in the Makefile"
        )
    return suites


def suite_test_path(root: Path, package: str, test: str) -> str:
    """The repo-relative source of one live suite: `tests/<test>.rs`, else `tests/<test>/main.rs`."""
    candidates = (
        f"crates/{package}/tests/{test}.rs",
        f"crates/{package}/tests/{test}/main.rs",
    )
    for candidate in candidates:
        if (root / candidate).is_file():
            return candidate
    raise HarnessError(
        f"missing live Btrfs conformance suite {package}/{test}: no "
        + " or ".join(candidates)
        + "; next: fix LIVE_SUITES in the Makefile"
    )


def toolchain_noop(droplet: Droplet, known_hosts: Path, identity: Identity) -> None:
    """A provisioned VM's pinned toolchain is a no-op: a rerun finds both pins and downloads nothing.

    Provisioning installed Node.js and pnpm. This reruns the same rendered step on the VM and
    requires its gate to answer `already installed`. The unit lab never fetches the tarball, so
    this live check owns the no-op property.
    """
    result = run_remote_script(
        droplet, known_hosts, identity, "toolchain-noop", render_toolchain_install()
    )
    step_failed("toolchain no-op", result, droplet, known_hosts)
    if "already installed" not in (result.stdout or ""):
        raise HarnessError(
            "the pinned toolchain step did not answer `already installed` on the VM; "
            "next: check the node and pnpm pins, then re-run `tools/do_vm.py up`"
        )


def reset_cold_store(droplet: Droplet, known_hosts: Path, identity: Identity) -> None:
    """Reap leaked lab daemons, then delete the suite store: the run starts from a cold image cache.

    `test` runs this once before its suites. `suite --cold-store` runs it before every run, since a
    warm store at run 2 would silently change what `critical_status_live` asserts. A failed step
    raises a harness error, so no suite runs against a store that is not cold.
    """
    step_failed(
        "leaked daemon reap",
        run_remote_script(
            droplet, known_hosts, identity, "daemon-reap", render_daemon_reap()
        ),
        droplet,
        known_hosts,
    )
    step_failed(
        "cold store reset",
        run_remote_script(
            droplet, known_hosts, identity, "store-reset", render_store_reset()
        ),
        droplet,
        known_hosts,
    )


def cmd_test(args: argparse.Namespace) -> int:
    raw_identity = args.identity[0] if args.identity else None
    root = args.root
    suites = [
        (package, test, suite_test_path(root, package, test))
        for package, test in read_live_suites(root)
    ]
    identity = load_identity(raw_identity, home=args.home)
    droplet = single_droplet(args.doctl)
    known_hosts = known_hosts_for(root, droplet)

    marker = ready_probe(droplet, known_hosts, identity)
    if marker.returncode != 0:
        if marker.returncode == 255:
            transport_failure(marker, droplet, known_hosts)
        raise HarnessError(
            f"the droplet is not provisioned: {MARKER} is absent; run `tools/do_vm.py up`"
        )
    for _, _, path in suites:
        remote = f"{REMOTE_TREE}/{path}"
        probe = run_process(
            ssh_argv(droplet, known_hosts, identity, f"test -f {remote}"), check=False
        )
        if probe.returncode != 0:
            if probe.returncode == 255:
                transport_failure(probe, droplet, known_hosts)
            raise HarnessError(
                f"missing live Btrfs conformance suite {remote} on the VM; "
                "run `tools/do_vm.py sync` first"
            )

    cargo = run_process(
        ssh_argv(
            droplet,
            known_hosts,
            identity,
            f"{REMOTE_HOME}/.cargo/bin/cargo --version",
        ),
        check=False,
    )
    if cargo.returncode != 0:
        raise HarnessError(
            "cargo is not installed on the VM; provisioning is incomplete — re-run "
            "`tools/do_vm.py up`"
        )
    version = parse_cargo_version(cargo.stdout)
    required = tuple(int(part) for part in RUST_MIN_VERSION.split("."))
    if version < required:
        raise HarnessError(
            f"cargo {'.'.join(map(str, version))} is older than {RUST_MIN_VERSION}; "
            "provisioning is incomplete — re-run `tools/do_vm.py up`"
        )

    docker = run_process(
        ssh_argv(droplet, known_hosts, identity, suite_command("command -v docker")),
        check=False,
    )
    if docker.returncode == 0:
        raise HarnessError(
            f"docker is installed on {droplet.ip}; the lab VM must prove the Docker-free path"
        )

    toolchain_noop(droplet, known_hosts, identity)
    build_product(droplet, known_hosts, identity)
    install_product(droplet, known_hosts, identity)
    reset_cold_store(droplet, known_hosts, identity)

    failed_rc = 0
    for package, test, _ in suites:
        result = run_suite_command(
            droplet,
            known_hosts,
            identity,
            cargo_command(live_suite_args(package, test)),
        )
        if result.returncode != 0:
            failed_rc = result.returncode
            break
    return finish_run(droplet, known_hosts, identity, failed_rc)
