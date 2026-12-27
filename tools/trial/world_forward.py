#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""The host's forward to the lab VM's world ingress (#448).

The agent runs on this host and every world runs on the VM, whose ingress listens on :80, a port this host cannot
bind without root. This module runs one `ssh -N -L` from unprivileged local ports to the VM's :80, with the
harness identity and ssh options that do_vm uses. It holds no VM gate. It forwards only: no reverse forward and no
agent forwarding, so the VM gets no access to this host. The wrapper rewrites a world's URL in its replies to carry
the forward's port.

    world_forward.py start|status|stop
"""

from __future__ import annotations

import json
import os
import re
import signal
import socket
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from do_vm.doctl import Doctl, single_droplet  # noqa: E402
from do_vm.identity import load_identity  # noqa: E402
from do_vm.ssh import known_hosts_for, ssh_argv  # noqa: E402

REPO = Path(__file__).resolve().parents[2]
TRIAL_ROOT = Path("/var/tmp/slipfork-sandbox-trial")
STATE = TRIAL_ROOT / "forward.json"
LOG = TRIAL_ROOT / "forward.log"
PORT = 18080
VM_INGRESS = 80
# a world's URL as the VM's ingress names it: no port, so the rewrite adds the forward's one
WORLD_URL = re.compile(
    rb"http://([A-Za-z0-9-]+\.localhost)(?=[/\"'\s\\,)]|$)", re.MULTILINE
)


def forward_options(port: int) -> list[str]:
    """The forward's ssh options: local ports to the VM's ingress, on IPv4 and IPv6 loopback, and nothing else."""
    return [
        "-N",
        "-o",
        "ExitOnForwardFailure=yes",
        "-o",
        "ForwardAgent=no",
        "-o",
        "ServerAliveInterval=30",
        "-o",
        "ServerAliveCountMax=3",
        "-L",
        f"127.0.0.1:{port}:127.0.0.1:{VM_INGRESS}",
        "-L",
        f"[::1]:{port}:127.0.0.1:{VM_INGRESS}",
    ]


def forward_argv(port: int = PORT) -> list[str]:
    """The harness's own ssh command to the droplet (identity, known hosts), with the forward's options."""
    droplet = single_droplet(Doctl())
    argv = ssh_argv(droplet, known_hosts_for(REPO, droplet), load_identity(None), None)
    host = argv.pop()
    return [*argv, *forward_options(port), host]


def listening(port: int) -> bool:
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=1):
            return True
    except OSError:
        return False


def read_state() -> dict[str, object] | None:
    try:
        return json.loads(STATE.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None


def running(state: dict[str, object] | None) -> bool:
    """The recorded forward's process is alive and its local port listens."""
    if not state:
        return False
    try:
        os.kill(int(state["pid"]), 0)  # type: ignore[call-overload]
        return listening(int(state["port"]))  # type: ignore[call-overload]
    except (OSError, KeyError, TypeError, ValueError):
        return False


def published_port() -> int | None:
    """The port a world's URL carries in the wrapper's replies: the recorded forward's, or None without one."""
    state = read_state()
    if not state:
        return None
    try:
        return int(state["port"])  # type: ignore[call-overload]
    except (KeyError, TypeError, ValueError):
        return None


def start(port: int = PORT) -> dict[str, object]:
    """Starts the forward unless it is running; a forward that died is started again."""
    state = read_state()
    if running(state):
        return state  # type: ignore[return-value]
    LOG.parent.mkdir(parents=True, exist_ok=True)
    with LOG.open("ab") as log:
        proc = subprocess.Popen(
            forward_argv(port),
            stdin=subprocess.DEVNULL,
            stdout=log,
            stderr=log,
            start_new_session=True,
            cwd=REPO,
        )
    deadline = time.monotonic() + 30
    while not listening(port):
        if proc.poll() is not None:
            raise RuntimeError(f"the world forward exited {proc.returncode}; see {LOG}")
        if time.monotonic() > deadline:
            os.killpg(proc.pid, signal.SIGTERM)
            raise RuntimeError(
                f"the world forward did not listen on 127.0.0.1:{port} within 30 s; see {LOG}"
            )
        time.sleep(0.3)
    state = {"pid": proc.pid, "port": port, "started": time.time()}
    STATE.write_text(json.dumps(state), encoding="utf-8")
    return state


def stop() -> bool:
    """Stops the recorded forward and forgets it; false when none was recorded."""
    state = read_state()
    if not state:
        return False
    try:
        os.killpg(int(state["pid"]), signal.SIGTERM)  # type: ignore[call-overload]
    except (OSError, KeyError, TypeError, ValueError):
        pass
    STATE.unlink(missing_ok=True)
    return True


def forward_urls(blob: bytes, port: int) -> bytes:
    """Every world URL in a reply, with the forward's port: http://<world>.localhost -> ...localhost:<port>."""
    return WORLD_URL.sub(
        lambda match: b"http://" + match.group(1) + b":" + str(port).encode(), blob
    )


def main(argv: list[str]) -> int:
    command = argv[0] if argv else "status"
    if command == "start":
        print(json.dumps(start(), sort_keys=True))
        return 0
    if command == "stop":
        print(json.dumps({"stopped": stop()}))
        return 0
    if command == "status":
        state = read_state()
        print(json.dumps({"running": running(state), "state": state}, sort_keys=True))
        return 0 if running(state) else 1
    print("usage: world_forward.py start|status|stop", file=sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
