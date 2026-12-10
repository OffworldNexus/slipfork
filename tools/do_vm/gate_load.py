"""The lab VM's load and its orphaned busy loops, shared by `suite` and `run-synced`.

A hold prints the VM's load and vCPU count before it syncs, and warns when the 1-minute load is above
2x the vCPUs, naming the top CPU burners. At the end of the hold it kills only orphaned busy loops:
`sh -c 'while :; do :; done'` reparented to init, owned by root or the suite user, and at least ten
minutes old. The VM only lists `ps` rows and runs the kill; the pure functions here decide which pids
die, and the kill reports which pids are still alive so the count line is confirmed, not assumed.
Diagnostics never fail a hold: a failed probe or reap is a `warning:` line. A load probe transport
failure (255) raises, as every other probe does.
"""

from __future__ import annotations

import sys
from collections.abc import Iterable
from dataclasses import dataclass
from pathlib import Path
from do_vm.config import REMOTE_USER, HarnessError, Droplet, Identity
from do_vm.proc import process_detail
from do_vm.ssh import run_remote_script, transport_failure

# The 1-minute load warns above this many runnable tasks per vCPU.
LOAD_WARN_PER_VCPU = 2

TOP_BURNERS = 3

# A leaked burner: reparented to init, and older than this. Only the owners below may be killed.
ORPHAN_MIN_AGE_SECONDS = 600

ORPHAN_OWNERS = frozenset({"root", REMOTE_USER})

# The leak's exact `ps` args, bare or with the quotes `ps` may show. Nothing looser matches.
BUSY_LOOP_ARGS = frozenset({"sh -c while :; do :; done", "sh -c 'while :; do :; done'"})

PS_ROWS = "ps -eww -o pid=,ppid=,user=,etimes=,args="

NO_ORPHANS_LINE = "0 orphaned busy loops"


@dataclass(frozen=True, slots=True)
class Burner:
    pid: int
    pcpu: float
    args: str


@dataclass(frozen=True, slots=True)
class LoadSnapshot:
    one: float
    five: float
    fifteen: float
    vcpus: int
    burners: tuple[Burner, ...]


@dataclass(frozen=True, slots=True)
class ProcessRow:
    pid: int
    ppid: int
    user: str
    etimes: int
    args: str


def parse_load_probe(text: str) -> LoadSnapshot:
    """The probe's tagged rows: `loadavg <proc text>`, `nproc <n>`, `burner <pid> <pcpu> <args>`.

    Raises `ValueError` with the reason when a required row is missing or malformed.
    """
    loads: tuple[float, float, float] | None = None
    vcpus: int | None = None
    burners: list[Burner] = []
    for raw in text.splitlines():
        tag, _, rest = raw.strip().partition(" ")
        if tag == "loadavg":
            fields = rest.split()
            if len(fields) < 3:
                raise ValueError(f"loadavg row {rest!r} has fewer than three loads")
            loads = (float(fields[0]), float(fields[1]), float(fields[2]))
        elif tag == "nproc":
            vcpus = int(rest)
        elif tag == "burner":
            pid, pcpu, args = rest.split(None, 2)
            burners.append(Burner(int(pid), float(pcpu), args.strip()))
    if loads is None:
        raise ValueError("the probe printed no loadavg row")
    if vcpus is None or vcpus < 1:
        raise ValueError("the probe printed no usable nproc row")
    return LoadSnapshot(*loads, vcpus, tuple(burners[:TOP_BURNERS]))


def is_overloaded(snapshot: LoadSnapshot) -> bool:
    """True only strictly above `LOAD_WARN_PER_VCPU` x vCPUs: exactly 2x is not a warning."""
    return snapshot.one > LOAD_WARN_PER_VCPU * snapshot.vcpus


def describe_burners(burners: Iterable[Burner]) -> str:
    """The top `TOP_BURNERS` burners, `;`-separated, one per command."""
    shown = [
        f"{burner.args} (pid {burner.pid}, {burner.pcpu:.1f}% CPU)"
        for burner in list(burners)[:TOP_BURNERS]
    ]
    return "; ".join(shown) if shown else "no ps rows"


def load_line(snapshot: LoadSnapshot) -> str:
    noun = "vCPU" if snapshot.vcpus == 1 else "vCPUs"
    return (
        f"vm load {snapshot.one:.2f} {snapshot.five:.2f} {snapshot.fifteen:.2f} "
        f"(1/5/15 min), {snapshot.vcpus} {noun}"
    )


def load_warning(snapshot: LoadSnapshot) -> str | None:
    if not is_overloaded(snapshot):
        return None
    limit = LOAD_WARN_PER_VCPU * snapshot.vcpus
    return (
        f"warning: VM load {snapshot.one:.2f} is above {LOAD_WARN_PER_VCPU}x "
        f"{snapshot.vcpus} vCPUs (limit {limit:.2f}); top CPU: "
        f"{describe_burners(snapshot.burners)}; "
        "next: stop the burner pid on the VM, or re-run once the load drops"
    )


def parse_process_row(line: str) -> ProcessRow | None:
    """One `ps -eww -o pid=,ppid=,user=,etimes=,args=` row, or None when it is not that shape."""
    fields = line.split(None, 4)
    if len(fields) != 5:
        return None
    pid, ppid, user, etimes, args = fields
    if not (pid.isdigit() and ppid.isdigit() and etimes.isdigit()):
        return None
    return ProcessRow(int(pid), int(ppid), user, int(etimes), args)


def is_orphaned_busy_loop(
    row: ProcessRow,
    *,
    owners: frozenset[str] = ORPHAN_OWNERS,
    min_age: int = ORPHAN_MIN_AGE_SECONDS,
) -> bool:
    return (
        row.ppid == 1
        and row.user in owners
        and row.args in BUSY_LOOP_ARGS
        and row.etimes >= min_age
    )


def orphan_busy_loop_pids(
    ps_lines: Iterable[str],
    *,
    owners: frozenset[str] = ORPHAN_OWNERS,
    min_age: int = ORPHAN_MIN_AGE_SECONDS,
) -> list[int]:
    """The pids of the orphaned busy loops among `ps` rows, in listing order. Nothing else matches."""
    pids: list[int] = []
    for line in ps_lines:
        row = parse_process_row(line)
        if row is not None and is_orphaned_busy_loop(
            row, owners=owners, min_age=min_age
        ):
            pids.append(row.pid)
    return pids


def survivors_of(kill_output: str) -> list[int]:
    """The pids the kill script reported as `alive <pid>`: still running after the KILL."""
    alive: list[int] = []
    for raw in kill_output.splitlines():
        tag, _, rest = raw.strip().partition(" ")
        if tag == "alive" and rest.strip().isdigit():
            alive.append(int(rest))
    return alive


def reaped_line(pids: list[int]) -> str:
    count = len(pids)
    loops = "loop" if count == 1 else "loops"
    pid_label = "pid" if count == 1 else "pids"
    return (
        f"reaped {count} orphaned busy {loops} "
        f"({pid_label} {', '.join(str(pid) for pid in pids)})"
    )


def render_load_probe() -> str:
    """One bash snippet: `/proc/loadavg`, `nproc`, and the top CPU rows of a `ps` snapshot."""
    return (
        "\n".join(
            [
                "set -u",
                "printf 'loadavg %s\\n' \"$(cat /proc/loadavg)\"",
                "printf 'nproc %s\\n' \"$(nproc)\"",
                "ps -eww -o pid=,pcpu=,args= --sort=-pcpu"
                f" | sed -n '1,{TOP_BURNERS}p' | sed 's/^/burner /'",
            ]
        )
        + "\n"
    )


def render_process_rows() -> str:
    """The VM side of the orphan scan: it lists `ps` rows only; `orphan_busy_loop_pids` decides."""
    return PS_ROWS + "\n"


def render_busy_loop_kill(pids: Iterable[int]) -> str:
    """TERM the pids, KILL any that survive a second, then print `alive <pid>` for each still alive.

    A pid is alive when `kill -0` finds it and it is not a zombie (a zombie has exited). The pids come
    from `orphan_busy_loop_pids`; the script only reports, and Python counts what is gone.
    """
    targets = " ".join(str(int(pid)) for pid in pids)
    return (
        "\n".join(
            [
                "set -u",
                f"kill -TERM {targets} 2>/dev/null || true",
                "sleep 1",
                f'for pid in {targets}; do if kill -0 "$pid" 2>/dev/null; then'
                ' kill -KILL "$pid" 2>/dev/null || true; fi; done',
                "sleep 0.5",
                f'for pid in {targets}; do if kill -0 "$pid" 2>/dev/null'
                ' && [ "$(ps -o stat= -p "$pid" 2>/dev/null | cut -c1)" != Z ];'
                ' then echo "alive $pid"; fi; done',
                "exit 0",
            ]
        )
        + "\n"
    )


def _warn(message: str) -> None:
    print(f"warning: {message}", file=sys.stderr, flush=True)


def report_load(droplet: Droplet, known_hosts: Path, identity: Identity) -> None:
    """Print the VM load and vCPU count at the start of a hold, with a warning when overloaded.

    A failed probe is a warning and the hold goes on. A transport failure (255) follows the
    convention and raises.
    """
    probe = run_remote_script(
        droplet, known_hosts, identity, "vm-load", render_load_probe()
    )
    if probe.returncode == 255:
        transport_failure(probe, droplet, known_hosts)
    if probe.returncode != 0:
        _warn(
            "could not read the VM load "
            f"({process_detail(probe) or f'exit {probe.returncode}'}); "
            "next: tools/do_vm.py ssh -- cat /proc/loadavg"
        )
        return
    try:
        snapshot = parse_load_probe(probe.stdout or "")
    except ValueError as error:
        _warn(
            f"could not read the VM load ({error}); "
            "next: tools/do_vm.py ssh -- cat /proc/loadavg"
        )
        return
    print(load_line(snapshot), flush=True)
    warning = load_warning(snapshot)
    if warning is not None:
        print(warning, file=sys.stderr, flush=True)


def reap_orphaned_busy_loops(
    droplet: Droplet, known_hosts: Path, identity: Identity
) -> None:
    """Kill the orphaned busy loops the rule selects, and count only the ones confirmed gone."""
    scan = run_remote_script(
        droplet, known_hosts, identity, "busy-loop-scan", render_process_rows()
    )
    if scan.returncode == 255:
        transport_failure(scan, droplet, known_hosts)
    if scan.returncode != 0:
        _warn(
            "could not list the VM's processes "
            f"({process_detail(scan) or f'exit {scan.returncode}'}); "
            "next: tools/do_vm.py ssh -- ps -eww -o pid,ppid,user,etimes,args"
        )
        return
    pids = orphan_busy_loop_pids(scan.stdout.splitlines())
    if not pids:
        print(NO_ORPHANS_LINE, flush=True)
        return
    kill = run_remote_script(
        droplet, known_hosts, identity, "busy-loop-kill", render_busy_loop_kill(pids)
    )
    if kill.returncode == 255:
        transport_failure(kill, droplet, known_hosts)
    targets = ", ".join(str(pid) for pid in pids)
    if kill.returncode != 0:
        _warn(
            f"could not kill orphaned busy loops {targets} "
            f"({process_detail(kill) or f'exit {kill.returncode}'}); "
            "next: tools/do_vm.py ssh -- kill -KILL <pid>"
        )
        return
    alive = survivors_of(kill.stdout or "")
    gone = [pid for pid in pids if pid not in alive]
    if alive:
        survivors = ", ".join(str(pid) for pid in alive)
        _warn(
            f"orphaned busy loops survived SIGKILL: pids {survivors}; "
            f"next: tools/do_vm.py ssh -- ps -fp {survivors}"
        )
    if gone:
        print(reaped_line(gone), flush=True)


def reap_at_hold_end(droplet: Droplet, known_hosts: Path, identity: Identity) -> None:
    """The end of a hold: reap the orphans, but only ever warn.

    Callers run it in a `finally`, after `finish_run`, so it never skips the lab-daemon reap or the
    unit check, and a harness error here never replaces the command's exit status or a pending error.
    """
    try:
        reap_orphaned_busy_loops(droplet, known_hosts, identity)
    except HarnessError as error:
        _warn(str(error))
