"""`do_vm.py sync`: stream the working tree and seed the demo and product."""

from __future__ import annotations

import argparse
import tarfile
from pathlib import Path, PurePosixPath
import guard
from do_vm.config import (
    REMOTE_USER,
    REMOTE_TREE,
    REMOTE_STAGING,
    SUITE_TEST_ROOT,
    EXCLUDED_TOP_LEVEL,
    HarnessError,
)
from do_vm.doctl import single_droplet
from do_vm.identity import load_identity
from do_vm.proc import run_process, stream_process
from do_vm.product import build_product, install_product
from do_vm.render_lab import render_sync_replace
from do_vm.render_toolchain import render_toolchain_install
from do_vm.ssh import known_hosts_for, ssh_argv, run_remote_script, step_failed
from do_vm.units import render_user_unit_sync
from do_vm.demo import seed_demo


def _git_files(root: Path, *args: str) -> list[PurePosixPath]:
    result = run_process(["git", "ls-files", *args, "-z"], cwd=root)
    return [PurePosixPath(raw) for raw in result.stdout.split("\0") if raw]


def _short_rev(root: Path) -> str:
    """The 7-char local HEAD for the `sync <rev>` demo message (`local` before any commit)."""
    result = run_process(
        ["git", "rev-parse", "--short=7", "HEAD"], cwd=root, check=False
    )
    return result.stdout.strip() or "local"


def _pruned(paths: list[PurePosixPath]) -> list[PurePosixPath]:
    return [
        path for path in paths if path.parts and path.parts[0] not in EXCLUDED_TOP_LEVEL
    ]


def _refuse_secrets(paths: list[PurePosixPath]) -> None:
    secrets = [str(path) for path in paths if guard.is_secret_env(path)]
    if secrets:
        raise HarnessError(
            "refusing to sync secret environment file(s): "
            + ", ".join(sorted(secrets))
            + " (only .env.example may be synced)"
        )


def _stream_tar(root: Path, paths: list[PurePosixPath], ssh: list[str]) -> None:
    process = stream_process(ssh)
    if process.stdin is None or process.stderr is None:
        raise HarnessError("could not open SSH stdin/stderr pipes")
    failure: OSError | tarfile.TarError | None = None
    try:
        with tarfile.open(fileobj=process.stdin, mode="w|") as archive:
            for relative in paths:
                absolute = root / relative
                if absolute.is_symlink() or absolute.exists():
                    archive.add(absolute, arcname=str(relative), recursive=False)
    except (OSError, tarfile.TarError) as error:
        failure = error
    finally:
        try:
            process.stdin.close()
        except OSError as error:
            failure = failure or error
    stderr = process.stderr.read().decode("utf-8", "replace").strip()
    returncode = process.wait()
    if returncode != 0 or failure is not None:
        detail = str(failure) if failure is not None else stderr or "no stderr"
        raise HarnessError(
            f"`ssh` tar-pipe into {REMOTE_STAGING} failed ({returncode}): {detail}"
        )


def cmd_sync(args: argparse.Namespace) -> int:
    return sync_tree(args, identity_path=None)


def sync_tree(args: argparse.Namespace, *, identity_path: str | None) -> int:
    """The `sync` steps. `run-synced` calls this with its own identity; `main` holds the gate."""
    root = args.root
    identity = load_identity(identity_path, home=args.home)
    droplet = single_droplet(args.doctl)
    sync_paths = _pruned(_git_files(root, "--cached", "--others", "--exclude-standard"))
    _refuse_secrets(sync_paths)
    known_hosts = known_hosts_for(root, droplet)
    run_process(
        ssh_argv(
            droplet,
            known_hosts,
            identity,
            f"rm -rf {REMOTE_STAGING} && mkdir -p {REMOTE_STAGING}",
        )
    )
    _stream_tar(
        root,
        sync_paths,
        ssh_argv(droplet, known_hosts, identity, f"tar -x -C {REMOTE_STAGING}"),
    )
    run_process(ssh_argv(droplet, known_hosts, identity, render_sync_replace()))
    run_process(
        ssh_argv(
            droplet,
            known_hosts,
            identity,
            f"install -d -o {REMOTE_USER} -g {REMOTE_USER} -m 700 {SUITE_TEST_ROOT}",
        )
    )
    step_failed(
        "toolchain",
        run_remote_script(
            droplet, known_hosts, identity, "toolchain", render_toolchain_install()
        ),
        droplet,
        known_hosts,
    )
    seed_demo(droplet, known_hosts, identity, _short_rev(root))
    build_product(droplet, known_hosts, identity)
    install_product(droplet, known_hosts, identity)
    step_failed(
        "slipfork.service sync",
        run_remote_script(
            droplet, known_hosts, identity, "unit-sync", render_user_unit_sync()
        ),
        droplet,
        known_hosts,
    )
    print(f"synced {len(sync_paths)} file(s) to {REMOTE_TREE} on {droplet.ip}")
    return 0
