"""SSH transport: argv, host-key and auth classification, remote script runs."""

from __future__ import annotations

import shlex
import subprocess
import time
from collections.abc import Callable
from pathlib import Path
from do_vm.config import (
    SSH_WAIT_TIMEOUT_SECONDS,
    COLD_BOOT_GRACE_SECONDS,
    REMOTE_USER,
    REMOTE_HOME,
    REMOTE_TREE,
    BUILD_PROFILE,
    SUITE_HOME,
    SUITE_TEST_ROOT,
    SUITE_RUNTIME_DIR,
    OWNER_HOME,
    TMPFS_MAGIC,
    MARKER,
    SSH_AUTH_FAILURE,
    SSH_HOST_KEY_FAILURE,
    HarnessError,
    Droplet,
    Identity,
)
from do_vm.proc import process_detail, run_process, wait_until


def known_hosts_for(root: Path, droplet: Droplet) -> Path:
    directory = root / ".slipfork" / "do-vm"
    directory.mkdir(parents=True, exist_ok=True, mode=0o700)
    return directory / f"known_hosts-{droplet.id}"


def ssh_argv(
    droplet: Droplet,
    known_hosts: Path,
    identity: Identity,
    remote: str | None,
    *,
    batch: bool = True,
    tty: bool = False,
) -> list[str]:
    # `remote` is a shell string sent as one SSH argv operand. Every interpolated operand is a
    # module constant, a `shlex.quote`-escaped extra, or a fixed path; no ambient state leaks in.
    argv = [
        "ssh",
        "-F",
        "/dev/null",
        "-o",
        "IdentitiesOnly=yes",
        "-o",
        "IdentityAgent=none",
        "-o",
        "ControlMaster=no",
        "-o",
        "ControlPath=none",
        "-o",
        "StrictHostKeyChecking=accept-new",
        "-o",
        f"UserKnownHostsFile={known_hosts}",
        "-o",
        "ConnectTimeout=10",
        "-i",
        str(identity.path),
    ]
    if batch:
        argv.extend(
            [
                "-o",
                "BatchMode=yes",
                "-o",
                "ServerAliveInterval=30",
                "-o",
                "ServerAliveCountMax=4",
            ]
        )
    if tty:
        argv.append("-t")
    argv.append(f"root@{droplet.ip}")
    if remote is not None:
        argv.append(remote)
    return argv


def is_auth_failure(detail: str) -> bool:
    return any(marker in detail for marker in SSH_AUTH_FAILURE)


def is_host_key_failure(detail: str) -> bool:
    return any(marker in detail for marker in SSH_HOST_KEY_FAILURE)


def raise_on_host_key(
    probe: subprocess.CompletedProcess[str], droplet: Droplet, known_hosts: Path
) -> None:
    detail = process_detail(probe)
    if is_host_key_failure(detail):
        raise HarnessError(
            f"SSH host-key check failed for {droplet.ip}; inspect {known_hosts} and delete it "
            "only if the droplet was recreated at the same address"
        )


def transport_failure(
    probe: subprocess.CompletedProcess[str], droplet: Droplet, known_hosts: Path
) -> None:
    raise_on_host_key(probe, droplet, known_hosts)
    detail = process_detail(probe)
    if is_auth_failure(detail):
        raise HarnessError(f"SSH authentication to {droplet.ip} was rejected: {detail}")
    raise HarnessError(f"cannot reach {droplet.ip} over SSH: {detail or 'no stderr'}")


def ready_probe(
    droplet: Droplet, known_hosts: Path, identity: Identity
) -> subprocess.CompletedProcess[str]:
    return run_process(
        ssh_argv(droplet, known_hosts, identity, f"test -f {MARKER}"), check=False
    )


def run_remote_script(
    droplet: Droplet,
    known_hosts: Path,
    identity: Identity,
    label: str,
    script: str,
) -> subprocess.CompletedProcess[str]:
    """Run one self-contained script over SSH stdin; `label` names the step for logs."""
    return run_process(
        ssh_argv(droplet, known_hosts, identity, f"bash -s {shlex.quote(label)}"),
        input_text=script,
        check=False,
    )


def step_failed(
    step: str,
    result: subprocess.CompletedProcess[str],
    droplet: Droplet,
    known_hosts: Path,
) -> None:
    """Print a step's transcript and raise on failure (transport failures stay distinct)."""
    for line in (result.stdout or "").splitlines():
        print(line)
    if result.returncode == 0:
        return
    detail = process_detail(result)
    if (
        result.returncode == 255
        or is_host_key_failure(detail)
        or is_auth_failure(detail)
    ):
        transport_failure(result, droplet, known_hosts)
    raise HarnessError(f"{step} on {droplet.ip} failed ({result.returncode}): {detail}")


def poll_or_raise(
    probe: Callable[[], subprocess.CompletedProcess[str]],
    *,
    droplet: Droplet,
    known_hosts: Path,
    timeout_seconds: int,
    message: Callable[[str], str],
    auth_grace_seconds: int = 0,
) -> None:
    """Poll until the probe succeeds; raise `message(last_detail)` at the deadline.

    Host-key changes abort immediately. Authentication rejections abort once the cold-boot
    grace has elapsed; before that they are treated as "sshd is not up yet".
    """
    start = time.monotonic()
    last = {"detail": ""}

    def attempt() -> bool | None:
        result = probe()
        if result.returncode == 0:
            return True
        detail = process_detail(result)
        raise_on_host_key(result, droplet, known_hosts)
        if is_auth_failure(detail) and time.monotonic() - start >= auth_grace_seconds:
            transport_failure(result, droplet, known_hosts)
        last["detail"] = detail
        return None

    wait_until(
        attempt,
        timeout_seconds=timeout_seconds,
        on_timeout=lambda: HarnessError(message(last["detail"] or "no stderr")),
    )


def wait_ssh(droplet: Droplet, known_hosts: Path, identity: Identity) -> None:
    poll_or_raise(
        lambda: run_process(
            ssh_argv(droplet, known_hosts, identity, "true"), check=False
        ),
        droplet=droplet,
        known_hosts=known_hosts,
        timeout_seconds=SSH_WAIT_TIMEOUT_SECONDS,
        auth_grace_seconds=COLD_BOOT_GRACE_SECONDS,
        message=lambda detail: (
            f"SSH did not become reachable at {droplet.ip} within "
            f"{SSH_WAIT_TIMEOUT_SECONDS // 60} minutes; last probe: {detail}"
        ),
    )


def suite_command(command: str) -> str:
    """One fixed envelope for every unprivileged remote suite command.

    `SLIPFORK_WORLD_INIT` names the helper beside the `slipfork` this run built, so a suite never
    boots a `/usr/bin` copy left from an older build (the product refuses one that is older, but
    the harness must not make it guess at all).
    """
    inner = (
        f"cd {REMOTE_TREE} && "
        f'runtime={SUITE_RUNTIME_DIR} && rm -rf "$runtime" && install -d -m 700 "$runtime" && '
        f'if [ "$(stat -f -c %t "$runtime")" != {TMPFS_MAGIC} ]; then '
        "echo 'slipfork: XDG_RUNTIME_DIR must be tmpfs; re-run `tools/do_vm.py up`' >&2; "
        "exit 1; fi; "
        f"exec env -i "
        f"HOME={SUITE_HOME} TMPDIR={SUITE_HOME}/tmp "
        f"XDG_RUNTIME_DIR={SUITE_RUNTIME_DIR} "
        f"SLIPFORK_TEST_ROOT={SUITE_TEST_ROOT} "
        f"SLIPFORK_WORLD_INIT={REMOTE_TREE}/target/{BUILD_PROFILE}/slipfork-world-init "
        f"CARGO_HOME={REMOTE_HOME}/.cargo RUSTUP_HOME={REMOTE_HOME}/.rustup "
        f"PATH={REMOTE_HOME}/.cargo/bin:/usr/local/bin:/usr/bin:/bin "
    ) + command
    return f"/usr/sbin/runuser -u {REMOTE_USER} -- bash -c {shlex.quote(inner)}"


def owner_envelope(command: str) -> str:
    """Owner SSH envelope for forwarded commands: state on the volume, no login shell."""
    return (
        f"if [ -d {REMOTE_TREE} ]; then cd {REMOTE_TREE}; fi; "
        f"export HOME={OWNER_HOME} TMPDIR={OWNER_HOME}/tmp; "
        f"export CARGO_HOME={REMOTE_HOME}/.cargo RUSTUP_HOME={REMOTE_HOME}/.rustup; "
        f"export PATH={REMOTE_TREE}/target/debug:{REMOTE_HOME}/.cargo/bin:"
        "/usr/local/bin:/usr/bin:/bin; "
        f"{command}"
    )


def owner_shell_envelope() -> str:
    """Interactive owner shell: the same envelope plus the built-CLI assertion."""
    return owner_envelope(
        "command -v slipfork >/dev/null || "
        "{ echo 'target/debug/slipfork missing; run tools/do_vm.py test first' >&2; "
        "exit 1; }; "
        "exec bash --noprofile --norc"
    )


def forwarded_command(remote: list[str]) -> list[str]:
    """The operands after the `--` separator that argparse keeps in a REMAINDER list."""
    return list(remote[1:]) if remote[:1] == ["--"] else list(remote)


def owner_command_argv(
    droplet: Droplet,
    known_hosts: Path,
    identity: Identity,
    forwarded: list[str],
) -> list[str]:
    """Non-interactive `ssh` argv that runs `forwarded` in the owner envelope.

    The one builder for `ssh -- <command>` and `run-synced`, so both reach the VM the same way.
    """
    remote = owner_envelope(" ".join(shlex.quote(arg) for arg in forwarded))
    return ssh_argv(droplet, known_hosts, identity, remote, batch=False)
