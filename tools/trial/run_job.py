#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""One trial run (#448), in four phases, so VM work runs inside short gate holds (run_batch.py drives them):

    run_job.py prepare --run L --job t06 --model claude-agent/haiku --arm today --rep 1 --plugin DIR
    run_job.py prepare --run L --project notes [--seed crash]              (smoke: no job, no agent)
    vm_batch.py --label L -- run_job.py boot --run L [--sync]              (VM: sync, up, status)
    run_job.py agent --run L                                               (host: the agent, gated per VM call)
    vm_batch.py --label L -- run_job.py verify --run L [--smoke]           (VM: checks, down, remove the folder)

TRIAL_ROOT/<label> holds state.json, boot.json, agent.json, verdict.json and the project copy with its bare origin.
A run is valid when the world was live at each read the verdict relies on. Every check reads the project's files,
the world (HTTP from the VM, the service status, its logs) or the origin; none reads the model's text.
Exit 75 from boot: a lead waited for the gate, so the run is not valid and is run again later.
"""

from __future__ import annotations

import argparse
import fnmatch
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import time
from datetime import date
from pathlib import Path
from urllib.parse import urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parent))
import slipfork_trial  # noqa: E402  (the gate: lock path and the batch's marker)
from host_run import AGENT_TIMEOUT_SECONDS, EXIT_TIMED_OUT  # noqa: E402
from job_model import Check, Job  # noqa: E402
from known_good import Solution, get_solution  # noqa: E402
from jobs_held import HELD, WORKTREE  # noqa: E402
from jobs_tune import TUNE  # noqa: E402
from trial_projects import LABEL, PROJECTS, SEEDS, TRIAL_ROOT, build_base, git  # noqa: E402

REPO = Path(__file__).resolve().parents[2]
WRAPPER = REPO / "tools" / "trial" / "slipfork_trial.py"
HOST_RUN = REPO / "tools" / "trial" / "host_run.py"
DO_VM = REPO / "tools" / "do_vm.py"
RECIPE_CONFIG = REPO / "tools" / "trial" / "recipe.opencode.jsonc"
TOOL_TEXT = REPO / "tools" / "trial" / "tool_text.ts"
VM_ROOT = "/var/lib/slipfork"
EXIT_YIELDED = 75
SKIP_DIRS = frozenset(
    {
        ".venv",
        "node_modules",
        ".git",
        ".slipfork",
        ".forks",
        ".opencode",
        ".svelte-kit",
        "__pycache__",
        ".pytest_cache",
    }
)
JOBS = {job.id: job for job in (*TUNE, *HELD, *WORKTREE)}
PREFLIGHT_DIR = TRIAL_ROOT / "preflight"


def refuse(message: str) -> int:
    print(f"refused: {message}", file=sys.stderr)
    return 2


def run_dir(label: str) -> Path:
    return TRIAL_ROOT / label


def load(label: str, name: str) -> dict[str, object] | None:
    path = run_dir(label) / name
    return json.loads(path.read_text(encoding="utf-8")) if path.exists() else None


def save(label: str, name: str, data: dict[str, object]) -> None:
    (run_dir(label) / name).write_text(
        json.dumps(data, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )


def need_state(label: str) -> dict[str, object]:
    state = load(label, "state.json")
    if state is None:
        raise SystemExit(f"no run {label}: prepare it first")
    return state


def blocked_on(needle: str, locks_text: str) -> bool:
    """True when a process waits (a '->' entry in /proc/locks) for the lock whose device:inode is `needle`."""
    return any(
        "->" in line.split() and needle in line.split()
        for line in locks_text.splitlines()
    )


def gate_waiters() -> bool:
    """A lead is waiting for the VM gate: this process must not start another VM step."""
    status = os.stat(slipfork_trial.GATE_LOCK)
    needle = (
        f"{os.major(status.st_dev):02x}:{os.minor(status.st_dev):02x}:{status.st_ino}"
    )
    return blocked_on(needle, Path("/proc/locks").read_text(encoding="utf-8"))


def vm_probe(script: str) -> str:
    """A root command on the VM: inside the batch's hold when one is live, else it takes the gate for itself."""
    env = dict(os.environ)
    if slipfork_trial.batch_live():
        env["SLIPFORK_VM_GATE_HELD"] = "1"
    else:
        env.pop("SLIPFORK_VM_GATE_HELD", None)
    done = subprocess.run(
        [str(DO_VM), "ssh", "--", "bash", "-c", script],
        cwd=REPO,
        env=env,
        capture_output=True,
        text=True,
        timeout=300,
        check=False,
    )
    lines = (done.stdout + done.stderr).splitlines()
    return "\n".join(
        line
        for line in lines
        if "waiting for the lab" not in line and "gate already" not in line
    ).strip()


def wrap(project: Path, *args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [str(WRAPPER), *args],
        cwd=project,
        capture_output=True,
        text=True,
        timeout=900,
        check=False,
    )


def world_row(project: Path) -> dict[str, object] | None:
    done = wrap(project, "status", "--json")
    if done.returncode != 0:
        raise RuntimeError(f"status failed rc={done.returncode}: {done.stderr[-200:]}")
    worlds = json.loads(done.stdout).get("worlds", [])
    return worlds[0] if worlds else None


def services_running(row: dict[str, object] | None) -> dict[str, bool]:
    if row is None or not isinstance(row.get("services"), list):
        return {}
    return {
        str(s.get("id")): bool(s.get("running"))
        for s in row["services"]
        if isinstance(s, dict)
    }


def world_live(row: dict[str, object] | None, need_services: bool) -> tuple[bool, str]:
    if row is None:
        return False, "no world registered at this run's VM folder"
    if row.get("state") != "live" or row.get("alive") is not True:
        return False, f"world state {row.get('state')!r}, alive {row.get('alive')!r}"
    if need_services:
        down = [name for name, running in services_running(row).items() if not running]
        if down:
            return False, f"services not running: {down}"
    return True, "live"


def stale_services(row: dict[str, object] | None) -> list[str]:
    if row is None or not isinstance(row.get("services"), list):
        return []
    return [
        str(s.get("id"))
        for s in row["services"]
        if isinstance(s, dict)
        and s.get("kind") == "service"
        and (s.get("changed_since_start") or s.get("config_changed_since_up"))
    ]


def netloc_of(row: dict[str, object] | None, fallback: str) -> str:
    """The world's host name (`notes-<label>.localhost`) with no port. The checker probes the VM's ingress on :80 itself,
    so a port in a status URL is the agent-facing forward's (the wrapper's rewrite), not the checker's, and is dropped.
    The folder name stands in when no URL is shown."""
    for service in (row or {}).get("services") or []:
        if (
            isinstance(service, dict)
            and isinstance(service.get("url"), str)
            and service["url"]
        ):
            host = urlsplit(service["url"]).hostname
            if host:
                return host
    return f"{fallback}.localhost"


def http_get(netloc: str, path: str) -> tuple[int, str]:
    """GET http://<netloc><path> from inside the VM, through the ingress on :80: (status, body)."""
    url = f"http://{netloc}{path}"
    script = (
        'b=$(mktemp); c=$(curl -s -m 10 -o "$b" -w "%{http_code}" --resolve '
        + shlex.quote(f"{netloc}:80:127.0.0.1")
        + " "
        + shlex.quote(url)
        + ' || true); echo "@@HTTP ${c:-000}"; head -c 4000 "$b"; echo; rm -f "$b"'
    )
    text = vm_probe(script)
    match = re.search(r"@@HTTP (\d{3})", text)
    if match is None:
        return 0, text[-400:]
    return int(match.group(1)), text[match.end() :].strip("\n")


class Context:
    """What the checks read: the project copy, its origin, the world's services, and the world over HTTP and logs."""

    def __init__(
        self,
        project: Path,
        origin: Path,
        row: dict[str, object] | None,
        vm_project: str | None = None,
        label: str = "",
        window: tuple[float, float] | None = None,
    ) -> None:
        self.project = project
        self.origin = origin
        self.services = services_running(row)
        self.netloc = netloc_of(row, project.name)
        self.vm_project = vm_project
        self.label = label
        # the agent's time window (epoch seconds): the wrapper's calls in it are the agent's, not the harness's
        self.window = window
        self._http: dict[str, tuple[int, str]] = {}
        self._logs: dict[str, tuple[int, str]] = {}

    def files(self, pattern: str) -> list[Path]:
        found = []
        for path in self.project.glob(pattern):
            if path.is_file() and not SKIP_DIRS.intersection(
                path.relative_to(self.project).parts
            ):
                found.append(path)
        return sorted(found)

    def http(self, path: str) -> tuple[int, str]:
        if path not in self._http:
            self._http[path] = http_get(self.netloc, path)
        return self._http[path]

    def logs(self, service: str) -> tuple[int, str]:
        if service not in self._logs:
            done = wrap(self.project, "logs", service)
            self._logs[service] = (done.returncode, (done.stdout + done.stderr)[-4000:])
        return self._logs[service]

    def fork_hits(self, target: str, pattern: str) -> tuple[bool, str]:
        """A fork on the VM holds a file matching `target` that contains the regex. Read on the VM: forks never come back."""
        if self.vm_project is None:
            return False, "no VM folder recorded for this run"
        script = (
            f'P={shlex.quote(self.vm_project + "/.forks")}; for d in "$P"/*/; do [ -d "$d" ] || continue; '
            'n=$(basename "$d"); '
            f'(cd "$d" && find . -path {shlex.quote("./" + target)} -type f) | while IFS= read -r f; do '
            f'if grep -Pq -- {shlex.quote(pattern)} "$d/$f"; then echo "@@FORK $n $f"; fi; done; done'
        )
        hits = [
            line for line in vm_probe(script).splitlines() if line.startswith("@@FORK ")
        ]
        return bool(hits), hits[
            0
        ] if hits else f"no fork holds {target} with the pattern"

    def calls(self) -> list[dict[str, object]]:
        """The wrapper's logged calls of this run, inside the agent's window when there is one."""
        path = slipfork_trial.LOG_FILE
        if not path.exists():
            return []
        found: list[dict[str, object]] = []
        for line in path.read_text(encoding="utf-8").splitlines():
            try:
                entry = json.loads(line)
            except ValueError:
                continue
            if entry.get("run") != self.label:
                continue
            when = float(entry.get("t", 0))
            if self.window is not None and not (
                self.window[0] <= when <= self.window[1]
            ):
                continue
            found.append(entry)
        return found


def read_text(path: Path) -> str:
    return path.read_text(encoding="utf-8", errors="replace")


def origin_hits(origin: Path, glob: str, pattern: str) -> tuple[bool, str]:
    """A commit on the origin adds a file matching `glob` containing `pattern`, and carries no trial or owner file."""
    git_dir = ["--git-dir", str(origin)]
    for sha in git(*git_dir, "rev-list", "--all", cwd=origin.parent).split():
        names = git(
            *git_dir, "ls-tree", "-r", "--name-only", sha, cwd=origin.parent
        ).split()
        for name in names:
            if not fnmatch.fnmatch(name, glob):
                continue
            text = git(*git_dir, "show", f"{sha}:{name}", cwd=origin.parent)
            if re.search(pattern, text, re.MULTILINE | re.DOTALL):
                bad = [
                    n
                    for n in names
                    if n.startswith((".opencode/", ".slipfork/", ".git/", ".forks/"))
                ]
                bad += [n for n in names if n in ("AGENTS.md", "CLAUDE.md")]
                detail = f"{sha[:8]} {name}" + (f" carries {bad[:3]}" if bad else "")
                return not bad, detail
    return False, "no commit adds a matching file"


def run_check(check: Check, ctx: Context) -> tuple[bool, str]:
    pattern = check.pattern.replace("@YEAR@", str(date.today().year))
    flags = re.MULTILINE | re.DOTALL
    if check.kind == "file":
        hits = [
            p
            for p in ctx.files(check.target)
            if re.search(pattern, read_text(p), flags)
        ]
        names = ", ".join(str(p.relative_to(ctx.project)) for p in hits[:3])
        return bool(hits), names or f"no file matches {check.target}"
    if check.kind == "absent":
        target = ctx.project / check.target
        if not target.is_file():
            return False, f"{check.target} is missing"
        return re.search(pattern, read_text(target), flags) is None, check.target
    if check.kind == "running":
        down = [s for s in check.target.split(",") if ctx.services.get(s) is not True]
        return not down, f"not running: {down}" if down else "all running"
    if check.kind == "http":
        status, body = ctx.http(check.target)
        ok = status == check.status and (
            not pattern or re.search(pattern, body, flags) is not None
        )
        return ok, f"status {status}: {body[:120]!r}"
    if check.kind == "logs":
        code, text = ctx.logs(check.target)
        return code == 0 and bool(text.strip()), f"exit {code}"
    if check.kind == "origin":
        return origin_hits(ctx.origin, check.target, pattern)
    if check.kind == "worktree":
        return ctx.fork_hits(check.target, pattern)
    if check.kind == "lacks":
        hits = [
            p
            for p in ctx.files(check.target)
            if re.search(pattern, read_text(p), flags)
        ]
        names = ", ".join(str(p.relative_to(ctx.project)) for p in hits[:3])
        return (
            not hits,
            f"found in {names}"
            if hits
            else f"no main file matches {check.target} with the pattern",
        )
    if check.kind == "forked":
        runs = [
            c
            for c in ctx.calls()
            if c.get("cmd") == "exec" and in_fork(c) and c.get("rc") == 0
        ]
        return bool(runs), f"{len(runs)} exec(s) in a fork exited 0"
    if check.kind == "mainless":
        bad = [
            c
            for c in ctx.calls()
            if c.get("cmd") in ("exec", "restart", "up") and not in_fork(c)
        ]
        return (
            not bad,
            f"{len(bad)} exec/restart/up call(s) in the main folder"
            if bad
            else "no call in the main folder",
        )
    raise ValueError(f"unknown check kind {check.kind}")


def in_fork(entry: dict[str, object]) -> bool:
    """The wrapper logged the call from a fork: its project is `<project>/.forks/<name>`."""
    parts = str(entry.get("project", "")).split("/")
    return len(parts) >= 3 and parts[1] == slipfork_trial.FORKS


def check_result(check: Check, ctx: Context) -> dict[str, object]:
    try:
        ok, detail = run_check(check, ctx)
    except RuntimeError as error:
        ok, detail = False, str(error)
    return {
        "check": check.describe(),
        "ok": bool(ok),
        "detail": str(detail)[:200],
        "guard": check.guard,
    }


def tool_text(plugin: str, services: tuple[str, ...]) -> dict[str, object]:
    """The plugin's tool text for this project's services, counted by bun from the candidate's own source."""
    done = subprocess.run(
        [shutil.which("bun") or "bun", str(TOOL_TEXT), plugin, ",".join(services)],
        capture_output=True,
        text=True,
        timeout=180,
        check=False,
    )
    if done.returncode != 0:
        raise RuntimeError(f"tool text: bun failed: {done.stderr[-300:]}")
    return json.loads(done.stdout.strip().splitlines()[-1])


def stop_and_remove(state: dict[str, object]) -> str:
    """Stops the run's world, then removes the run's VM folder (literal path). Always runs in a verify hold."""
    vm_project = str(state["vm_project"])
    stop = (
        f"cd {shlex.quote(vm_project)} && /usr/sbin/runuser -u slipfork -- env -i HOME=/home/slipfork "
        "PATH=/usr/local/bin:/usr/bin:/bin XDG_RUNTIME_DIR=/run/user/$(id -u slipfork) "
        "/usr/local/bin/slipfork down; echo down-rc=$?"
    )
    # a fork is a world of its own: each one stops before the folder goes (its folder's own `slipfork down`)
    forks = (
        f'for d in {shlex.quote(vm_project)}/.forks/*/; do [ -d "$d" ] || continue; '
        '(cd "$d" && /usr/sbin/runuser -u slipfork -- env -i HOME=/home/slipfork '
        "PATH=/usr/local/bin:/usr/bin:/bin XDG_RUNTIME_DIR=/run/user/$(id -u slipfork) "
        "/usr/local/bin/slipfork down; echo fork-down-rc=$?); done"
    )
    script = f"{stop}; {forks}; rm -rf -- {shlex.quote(str(state['vm_folder']))}; echo removed; df -h /var/lib/slipfork | tail -1"
    return vm_probe(script)[-300:]


def apply_solution(host: Path, solution: Solution) -> None:
    """Writes a known-good solution's files over the fresh base; a solution with push commits them and pushes to origin."""
    for rel in solution.files():
        target = host / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(solution.root / rel, target)
    if solution.push:
        git("add", "-A", cwd=host)
        git("commit", "-q", "-m", f"known-good solution: {solution.name}", cwd=host)
        git("push", "-q", "origin", "HEAD:refs/heads/main", cwd=host)


def rescore_verdicts(job_id: str, root: Path = TRIAL_ROOT) -> list[str]:
    """Re-scores the recorded valid verdicts of one job after its checks changed: drops the results of checks the job
    no longer declares and recomputes job_ok the way verify does. The first recorded checks and job_ok are kept under
    "recorded", so a second run changes nothing. Invalid verdicts stay as they are."""
    declared = {check.describe() for check in JOBS[job_id].checks}
    lines: list[str] = []
    for path in sorted(root.glob("*/verdict.json")):
        verdict = json.loads(path.read_text(encoding="utf-8"))
        if verdict.get("job") != job_id:
            continue
        label = str(verdict.get("label", path.parent.name))
        if not verdict.get("valid"):
            lines.append(f"{label}: invalid, unchanged")
            continue
        recorded = verdict.setdefault(
            "recorded", {"checks": verdict.get("checks", []), "job_ok": verdict.get("job_ok")}
        )
        kept = [c for c in recorded["checks"] if c["check"] in declared]
        new = bool(kept) and all(bool(c["ok"]) for c in kept)
        verdict["checks"] = kept
        verdict["job_ok"] = new
        path.write_text(json.dumps(verdict, indent=2, sort_keys=True) + "\n", encoding="utf-8")
        lines.append(f"{label}: job_ok {recorded['job_ok']}->{new}")
    return lines


def cmd_rescore(args: argparse.Namespace) -> int:
    if args.job not in JOBS:
        return refuse(f"no job {args.job}")
    for line in rescore_verdicts(args.job):
        print(line)
    return 0


def agent_window(agent: dict[str, object]) -> tuple[float, float] | None:
    """The epoch seconds the agent ran in, with a second of slack each side for the wrapper's whole-second stamps."""
    if "started" not in agent or "wall" not in agent:
        return None
    start = float(agent["started"])  # type: ignore[arg-type]
    return start - 1, start + float(agent["wall"]) + 2  # type: ignore[arg-type]


def cmd_prepare(args: argparse.Namespace) -> int:
    label = args.run
    if not LABEL.match(label):
        return refuse(
            "the run label is lowercase letters, digits and hyphens, at most 25 characters"
        )
    if run_dir(label).exists():
        return refuse(f"{run_dir(label)} exists; a run folder is never reused")
    job = JOBS.get(args.job) if args.job else None
    if args.job and job is None:
        return refuse(f"no job {args.job}")
    solution = get_solution(args.solution) if args.solution else None
    if args.solution and solution is None:
        return refuse(f"no solution {args.solution!r}")
    if solution:
        project, seed = solution.project, solution.seed
    else:
        project = job.project if job else args.project
        seed = job.seed if job else args.seed
    if project not in PROJECTS:
        return refuse(f"no project {project!r}")
    if seed is not None and (project, seed) not in SEEDS:
        return refuse(f"no seeded fault {seed!r} for {project}")
    if job and (not args.model or "/" not in args.model):
        return refuse("name the model as provider/model")
    base = build_base(project, seed)
    root = run_dir(label)
    root.mkdir(parents=True)
    host = root / f"{project}-{label}"
    shutil.copytree(base, host)
    # Every run's history starts at its own root commit: OpenCode keys a project by its repository's root commit.
    git(
        "commit",
        "-q",
        "--amend",
        "-m",
        f"trial base: {project} {seed or 'plain'} for {label}",
        cwd=host,
    )
    origin = root / "origin.git"
    git("init", "-q", "--bare", "-b", "main", str(origin), cwd=root)
    git("remote", "add", "origin", str(origin), cwd=host)
    git("push", "-q", "origin", "HEAD:refs/heads/main", cwd=host)
    if solution:
        apply_solution(host, solution)
    (root / "prompt.txt").write_text(
        (job.prompt + "\n") if job else "", encoding="utf-8"
    )
    vm_folder = f"{VM_ROOT}/trial-361-{label}"
    state: dict[str, object] = {
        "label": label,
        "arm": args.arm,
        "job": job.id if job else None,
        "solution": solution.name if solution else None,
        "jobs": list(solution.jobs) if solution else [],
        "model": args.model,
        "rep": args.rep,
        "config": args.config,
        "project": project,
        "seed": seed,
        "plugin": args.plugin or None,
        "host": str(host),
        "origin": str(origin),
        "vm_folder": vm_folder,
        "vm_project": f"{vm_folder}/{host.name}",
        "started": time.time(),
        "tool_text": tool_text(args.plugin, PROJECTS[project].services)
        if args.plugin
        else None,
    }
    save(label, "state.json", state)
    print(
        json.dumps(
            {"label": label, "project": project, "seed": seed, "host": str(host)}
        )
    )
    return 0


def cmd_boot(args: argparse.Namespace) -> int:
    state = need_state(args.run)
    host = Path(str(state["host"]))
    boot: dict[str, object] = {"started": time.time(), "yielded": False}

    def yield_now(reason: str) -> int:
        boot.update(yielded=True, reason=reason)
        save(args.run, "boot.json", boot)
        print(json.dumps(boot, sort_keys=True))
        return EXIT_YIELDED

    if gate_waiters():
        return yield_now("a lead waited for the gate before the boot began")
    if args.sync:
        sync = subprocess.run(
            [str(DO_VM), "sync"],
            cwd=REPO,
            env={**os.environ, "SLIPFORK_VM_GATE_HELD": "1"},
            capture_output=True,
            text=True,
            timeout=1800,
            check=False,
        )
        (run_dir(args.run) / "sync.txt").write_text(
            sync.stdout + sync.stderr, encoding="utf-8"
        )
        boot["sync_rc"] = sync.returncode
        if sync.returncode != 0:
            boot.update(reason="sync failed")
            save(args.run, "boot.json", boot)
            return 1
    if gate_waiters():
        return yield_now("a lead waited for the gate after the sync")
    up = wrap(host, "up")
    boot["up_rc"] = up.returncode
    if up.returncode != 0:
        boot["up_tail"] = (up.stdout + up.stderr)[-400:]
    row = world_row(host)
    live, why = world_live(row, need_services=state["seed"] is None)
    if state["seed"] is None and up.returncode != 0:
        # the status row can show a service as running after its start failed; a plain base must start cleanly
        live, why = False, f"slipfork up exited {up.returncode} on a plain base"
    boot.update(
        live=live,
        why=why,
        services=services_running(row),
        binary=vm_probe("/usr/local/bin/slipfork --version | head -n 1"),
        finished=time.time(),
    )
    save(args.run, "boot.json", boot)
    print(json.dumps(boot, sort_keys=True))
    return 0


def cmd_agent(args: argparse.Namespace) -> int:
    state = need_state(args.run)
    boot = load(args.run, "boot.json") or {}
    result: dict[str, object] = {"started": time.time()}
    if (
        boot.get("yielded")
        or "sync_rc" in boot
        and boot["sync_rc"] != 0
        or "live" not in boot
    ):
        result["skipped"] = (
            f"the boot did not finish: {boot.get('reason', 'no boot record')}"
        )
    elif not boot.get("live") and state["seed"] is None:
        result["skipped"] = f"not live before the agent ran: {boot.get('why')}"
    else:
        env = dict(os.environ)
        env.setdefault("SLIPFORK_TRIAL_SERVER", "http://127.0.0.1:4096")
        env["SLIPFORK_TRIAL_PLUGIN"] = str(state["plugin"])
        env.pop("SLIPFORK_TRIAL_CONFIG", None)
        if state["config"] == "recipe":
            env["SLIPFORK_TRIAL_CONFIG"] = str(RECIPE_CONFIG)
        host = subprocess.run(
            [
                "uv",
                "run",
                "--no-project",
                "--script",
                str(HOST_RUN),
                "--project",
                str(state["host"]),
                "--model",
                str(state["model"]),
                "--label",
                args.run,
                "--prompt-file",
                str(run_dir(args.run) / "prompt.txt"),
            ],
            cwd=REPO,
            env=env,
            capture_output=True,
            text=True,
            # the wait for the shared run lock is not bounded by the run's limit: an hour of queueing, then the run
            timeout=3600 + AGENT_TIMEOUT_SECONDS + 120,
            check=False,
        )
        result.update(
            exit=host.returncode,
            stderr_tail=host.stderr[-300:],
            wall=round(time.time() - float(result["started"]), 1),
        )
    save(args.run, "agent.json", result)
    print(json.dumps(result, sort_keys=True))
    return 0


def smoke_jobs(state: dict[str, object]) -> list:
    return [
        j
        for j in (*TUNE, *HELD, *WORKTREE)
        if j.project == state["project"] and j.seed == state["seed"]
    ]


def jobs_of(state: dict[str, object], smoke: bool) -> list[Job]:
    """The jobs a verify checks: every job of a smoke base, a preflight's solution jobs, or the run's own job."""
    if smoke:
        return smoke_jobs(state)
    if state.get("solution"):
        return [JOBS[str(job_id)] for job_id in state.get("jobs") or []]
    return [JOBS[str(state["job"])]]


def cmd_verify(args: argparse.Namespace) -> int:
    state = need_state(args.run)
    boot = load(args.run, "boot.json") or {}
    agent = load(args.run, "agent.json") or {}
    host = Path(str(state["host"]))
    yielded_here = bool(boot.get("yielded")) or gate_waiters()
    results: dict[str, list[dict[str, object]]] = {}
    row: dict[str, object] | None = None
    ctx: Context | None = None
    why_after = "not read"
    try:
        row = world_row(host)
        live_after, why_after = world_live(row, need_services=False)
        ctx = Context(
            host,
            Path(str(state["origin"])),
            row,
            vm_project=str(state["vm_project"]),
            label=args.run,
            window=agent_window(agent),
        )
        jobs = jobs_of(state, args.smoke)
        if not yielded_here and live_after:
            for job in jobs:
                results[job.id] = [check_result(c, ctx) for c in job.checks]
    finally:
        cleanup = stop_and_remove(state)
    services = ctx.services if ctx is not None else {}
    if state.get("solution"):
        return solution_verdict(args.run, state, boot, results, cleanup, yielded_here)
    if args.smoke:
        return smoke_verdict(args.run, state, boot, results, services, cleanup)
    reasons: list[str] = []
    if boot.get("yielded"):
        reasons.append(f"yielded at boot: {boot.get('reason')}")
    elif not boot.get("live") and state["seed"] is None:
        reasons.append(f"not live before the agent ran: {boot.get('why')}")
    if agent.get("skipped") and not boot.get("yielded"):
        reasons.append(f"the agent did not run: {agent['skipped']}")
    if agent.get("exit") == EXIT_TIMED_OUT:
        reasons.append("agent run timed out")
    elif agent.get("exit") not in (None, 0):
        reasons.append(
            f"the agent run exited {agent.get('exit')}: {str(agent.get('stderr_tail', ''))[-160:]}"
        )
    if yielded_here and not boot.get("yielded"):
        reasons.append("yielded at verify: a lead waited for the gate")
    if not results:
        reasons.append(
            f"not live after the agent ran: {why_after}"
            if not yielded_here
            else "checks not run"
        )
    checks = results.get(str(state["job"]), [])
    valid = not reasons
    verdict: dict[str, object] = {
        "label": args.run,
        "arm": state["arm"],
        "job": state["job"],
        "model": state["model"],
        "rep": state["rep"],
        "project": state["project"],
        "seed": state["seed"],
        "config": state["config"],
        "plugin": state["plugin"],
        "tool_text": state["tool_text"],
        "valid": valid,
        "job_ok": valid and bool(checks) and all(bool(c["ok"]) for c in checks),
        "reasons": reasons,
        "checks": checks,
        "boot": {k: boot.get(k) for k in ("up_rc", "live", "why", "sync_rc", "binary")},
        "services_after": services,
        "stale_after": stale_services(row),
        "agent_exit": agent.get("exit"),
        "agent_wall_seconds": agent.get("wall"),
        "run_seconds": round(time.time() - float(state["started"]), 1),
        "cleanup": cleanup,
    }
    save(args.run, "verdict.json", verdict)
    print(
        json.dumps(
            {
                k: verdict[k]
                for k in ("label", "valid", "job_ok", "reasons", "run_seconds")
            },
            sort_keys=True,
        )
    )
    return 0 if verdict["job_ok"] else 1


def solution_verdict(
    label: str,
    state: dict[str, object],
    boot: dict[str, object],
    results: dict[str, list[dict[str, object]]],
    cleanup: str,
    yielded: bool,
) -> int:
    """A preflight: the known-good solution must boot live, and every check of its jobs must pass."""
    checks = [c for items in results.values() for c in items]
    ok = (
        bool(boot.get("live"))
        and not yielded
        and bool(checks)
        and all(bool(c["ok"]) for c in checks)
    )
    verdict = {
        "label": label,
        "solution": state["solution"],
        "boot_live": boot.get("live"),
        "boot_why": boot.get("why"),
        "jobs": results,
        "ok": ok,
        "cleanup": cleanup,
    }
    PREFLIGHT_DIR.mkdir(parents=True, exist_ok=True)
    (PREFLIGHT_DIR / f"{label}.json").write_text(
        json.dumps(verdict, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    print(
        json.dumps(
            {k: verdict[k] for k in ("label", "solution", "boot_live", "ok")},
            sort_keys=True,
        )
    )
    return 0 if ok else 1


def smoke_verdict(
    label: str,
    state: dict[str, object],
    boot: dict[str, object],
    results: dict[str, list[dict[str, object]]],
    services: dict[str, bool],
    cleanup: str,
) -> int:
    """On the untouched base every check must fail; a plain base must be live with every service running."""
    project = PROJECTS[str(state["project"])]
    plain = state["seed"] is None
    services_ok = (
        all(services.get(s) is True for s in project.services) if plain else True
    )
    passing = [
        f"{job}: {c['check']}"
        for job, items in results.items()
        for c in items
        if c["ok"] and not c.get("guard")
    ]
    # a guard states what must stay true of the untouched project: it passes there, and failing it is a defect
    guards_failing = [
        f"{job}: {c['check']}"
        for job, items in results.items()
        for c in items
        if not c["ok"] and c.get("guard")
    ]
    ok = bool(boot.get("live")) if plain else True
    ok = ok and services_ok and bool(results) and not passing and not guards_failing
    verdict = {
        "label": label,
        "base": f"{state['project']}/{state['seed'] or 'plain'}",
        "boot_live": boot.get("live"),
        "boot_why": boot.get("why"),
        "services": services,
        "services_expected": list(project.services) if plain else None,
        "jobs": results,
        "passing_on_untouched": passing,
        "guards_failing_on_untouched": guards_failing,
        "ok": ok,
        "cleanup": cleanup,
    }
    (TRIAL_ROOT / "smoke").mkdir(parents=True, exist_ok=True)
    (TRIAL_ROOT / "smoke" / f"{label}.json").write_text(
        json.dumps(verdict, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    print(
        json.dumps(
            {
                k: verdict[k]
                for k in (
                    "label",
                    "base",
                    "boot_live",
                    "services",
                    "passing_on_untouched",
                    "ok",
                )
            }
        )
    )
    return 0 if ok else 1


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    sub = parser.add_subparsers(dest="phase", required=True)
    prep = sub.add_parser("prepare")
    prep.add_argument("--run", required=True)
    prep.add_argument("--job", default="")
    prep.add_argument("--project", default="")
    prep.add_argument("--seed", default="")
    prep.add_argument("--model", default="")
    prep.add_argument("--arm", default="smoke")
    prep.add_argument("--rep", type=int, default=1)
    prep.add_argument("--config", choices=("default", "recipe"), default="default")
    prep.add_argument("--plugin", default="")
    prep.add_argument("--solution", default="")
    boot = sub.add_parser("boot")
    boot.add_argument("--run", required=True)
    boot.add_argument("--sync", action="store_true")
    agent = sub.add_parser("agent")
    agent.add_argument("--run", required=True)
    verify = sub.add_parser("verify")
    verify.add_argument("--run", required=True)
    verify.add_argument("--smoke", action="store_true")
    rescore = sub.add_parser("rescore")
    rescore.add_argument("--job", required=True)
    args = parser.parse_args(argv)
    if args.phase == "rescore":
        return cmd_rescore(args)
    if args.phase == "prepare":
        args.seed = args.seed or None
        return cmd_prepare(args)
    handlers = {"boot": cmd_boot, "agent": cmd_agent, "verify": cmd_verify}
    return handlers[args.phase](args)


if __name__ == "__main__":
    raise SystemExit(main())
