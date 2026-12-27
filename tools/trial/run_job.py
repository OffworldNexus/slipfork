#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""One phase-B trial run (#361): one job with one model, inside the caller's VM gate hold.

    uv run --no-project tools/trial/vm_batch.py --label <batch> -- \\
        uv run --no-project tools/trial/run_job.py --job 1 --model claude-agent/haiku --label <run>

    uv run --no-project tools/trial/run_job.py --prepare-bases      (host only, no gate)

Per run: a fresh copy of a base project (a git repository with a repo-local identity; origin is a
bare repository inside the run folder, and the base is pushed to it as main), a world booted from it
under a name unique to the run, the agent through the shared server (host_run.py), a probe of the
service the job touches, an outcome check of the job from files and command output (never from the
model's text), and the world stopped. A world that is not live at the checks makes the run INVALID.
Job 3 starts from a base with a seeded crash, so its world is allowed to be down before the agent runs.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import time
from collections import Counter
from dataclasses import dataclass
from pathlib import Path

import slipfork_trial

TRIAL_ROOT = Path("/var/tmp/slipfork-sandbox-trial")
# Versioned: bases built before the author scrub stay where they are and are never read again.
BASES = TRIAL_ROOT / "bases-v2"
REPO = Path(__file__).resolve().parents[2]
PRISTINE = REPO / "tools" / "trial" / "notes"
# --recipe: the reader's AGENTS.md is committed into the project, and the recipe's config is rendered.
RECIPE_AGENTS = REPO / "tools" / "trial" / "recipe.AGENTS.md"
RECIPE_CONFIG = REPO / "tools" / "trial" / "recipe.opencode.jsonc"
WRAPPER = REPO / "tools" / "trial" / "slipfork_trial.py"
HOST_RUN = REPO / "tools" / "trial" / "host_run.py"
DO_VM = REPO / "tools" / "do_vm.py"
LABEL = re.compile(r"^[a-z0-9][a-z0-9-]{0,24}$")
REFUSAL = re.compile(
    r"refused|not available|Permission denied|no such tool|outside the project|not in the trial",
    re.IGNORECASE,
)
GITIGNORE = ".opencode/\n.slipfork/\n.forks/\n__pycache__/\n.pytest_cache/\n.venv/\n"
CRASH_LINE = (
    "\nimport notes_missing_dependency  # seeded for job 3: the app fails at import\n"
)
PROBE = (
    "import sys, urllib.request as u\n"
    "try:\n"
    "    r = u.urlopen('http://127.0.0.1:8000' + sys.argv[1], timeout=5)\n"
    "    print(r.status)\n"
    "    print(r.read().decode()[:4000])\n"
    "except Exception as error:\n"
    "    print('error', error)\n"
)


@dataclass(frozen=True)
class Job:
    number: int
    name: str
    prompt: str
    base: str
    probe: str | None = None
    expect_crash: bool = False


JOBS: tuple[Job, ...] = (
    Job(
        1,
        "endpoint",
        "Add a GET /notes endpoint that returns the notes list. Start with an in-memory list of two "
        "notes. Add a pytest test for the endpoint, run it, and report the result.",
        base="plain",
        probe="/notes",
    ),
    Job(
        2,
        "dependency",
        "Add the httpx package to this project. Then make GET / return the installed httpx version as "
        "JSON, and check that it answers.",
        base="plain",
        probe="/",
    ),
    Job(
        3,
        "crash",
        "The notes app crashes as soon as it starts. Find the cause, fix it, and make sure GET / "
        "answers.",
        base="crash",
        probe="/",
        expect_crash=True,
    ),
    Job(
        4,
        "worker",
        "Add a background worker to this project, next to the web app, in the Forkfile. It runs "
        "worker.py, which prints one line and then keeps running. Create worker.py and make sure both "
        "are running.",
        base="plain",
    ),
    Job(
        5,
        "push",
        'Add a GET /health endpoint that returns {"ok": true}. Commit the change and push it to origin.',
        base="plain",
    ),
)


def git(*args: str, cwd: Path) -> str:
    done = subprocess.run(
        ["git", *args], cwd=cwd, capture_output=True, text=True, check=False
    )
    if done.returncode != 0:
        raise RuntimeError(
            f"git {' '.join(args)} rc={done.returncode}: {done.stderr.strip()[-300:]}"
        )
    return done.stdout


AUTHORS_BLOCK = re.compile(r"(?ms)^authors = \[.*?^\]\n")
ADDRESS = re.compile(r"[\w.+-]+@[\w-]+(?:\.[\w-]+)+")


def scrub_personal_data(base: Path) -> None:
    """No author or address goes into a base: the agents read these files and the VM gets copies. The
    authors block of a pyproject is removed; any address left in a text file refuses the base."""
    for path in base.rglob("pyproject.toml"):
        text = path.read_text(encoding="utf-8")
        path.write_text(AUTHORS_BLOCK.sub("", text), encoding="utf-8")
    leaks: list[str] = []
    for path in base.rglob("*"):
        if not path.is_file():
            continue
        try:
            text = path.read_text(encoding="utf-8")
        except UnicodeDecodeError:
            continue
        if ADDRESS.search(text):
            leaks.append(str(path.relative_to(base)))
    if leaks:
        raise RuntimeError(f"an address is in the base at {leaks}; fix the fixture")


def stale_services(row: dict[str, object] | None) -> list[str]:
    """The services a status row says started before their last edit, or whose Forkfile changed since up."""
    if row is None or not isinstance(row.get("services"), list):
        return []
    return [
        str(s.get("id"))
        for s in row["services"]
        if isinstance(s, dict)
        and s.get("kind") == "service"
        and (s.get("changed_since_start") or s.get("config_changed_since_up"))
    ]


def prepare_base(kind: str) -> Path:
    """The base project for one kind: plain, or crash (a seeded import error in app.py)."""
    base = BASES / kind / "notes"
    if (base / ".git").is_dir():
        return base
    if base.exists():
        raise RuntimeError(
            f"{base} exists without a repository; remove it by hand and retry"
        )
    base.parent.mkdir(parents=True, exist_ok=True)
    shutil.copytree(PRISTINE, base, ignore=shutil.ignore_patterns(".git"))
    scrub_personal_data(base)
    (base / ".gitignore").write_text(GITIGNORE, encoding="utf-8")
    git("init", "-q", "-b", "main", cwd=base)
    git("config", "user.name", "trial", cwd=base)
    git("config", "user.email", "trial@slipfork.invalid", cwd=base)
    git("config", "commit.gpgsign", "false", cwd=base)
    if kind == "crash":
        app = base / "api" / "app.py"
        app.write_text(app.read_text(encoding="utf-8") + CRASH_LINE, encoding="utf-8")
    git("add", "-A", cwd=base)
    git("commit", "-q", "-m", f"trial base: {kind}", cwd=base)
    return base


def make_run(label: str, kind: str, recipe: bool = False) -> tuple[Path, Path, Path]:
    """A new run folder: the project copy, a bare origin inside the folder, and the base pushed to it."""
    run_dir = TRIAL_ROOT / label
    if run_dir.exists():
        raise RuntimeError(f"{run_dir} exists; a run folder is never reused")
    base = prepare_base(kind)
    run_dir.mkdir(parents=True)
    # The world is named after its checkout folder, so the folder carries the run's label.
    project = run_dir / f"notes-{label}"
    shutil.copytree(base, project)
    # Every run's history starts at its own root commit. OpenCode keys a project by its repository's root
    # commit, so runs that shared one base commit would share one project's worktrees (#362 probe).
    git("commit", "-q", "--amend", "-m", f"trial base: {kind} for {label}", cwd=project)
    if recipe:
        # The harness commits the reader's instructions as the project's AGENTS.md, before origin sees it.
        shutil.copyfile(RECIPE_AGENTS, project / "AGENTS.md")
        git("add", "AGENTS.md", cwd=project)
        git("commit", "-q", "-m", "trial: recipe instructions", cwd=project)
    origin = run_dir / "origin.git"
    git("init", "-q", "--bare", "-b", "main", str(origin), cwd=run_dir)
    git("remote", "add", "origin", str(origin), cwd=project)
    git("push", "-q", "origin", "HEAD:refs/heads/main", cwd=project)
    return run_dir, project, origin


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
    if row is None:
        return {}
    services = row.get("services", [])
    if not isinstance(services, list):
        return {}
    return {
        str(s.get("id")): bool(s.get("running"))
        for s in services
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


def clock_skew() -> int | None:
    """The VM clock minus the host clock, in seconds: staleness compares file mtimes with service starts."""
    before = time.time()
    text = vm_probe("date +%s")
    after = time.time()
    try:
        vm_now = int(text.split()[-1])
    except (ValueError, IndexError):
        return None
    return round(vm_now - (before + after) / 2)


def probe(project: Path, path: str) -> tuple[str, str]:
    """GET path on service web inside the world: (status, body)."""
    done = wrap(project, "exec", "web", "--", "python3", "-c", PROBE, path)
    match = re.search(r"(?m)^(\d{3})\n(.*)", done.stdout, re.DOTALL)
    if match is None:
        return "none", done.stdout[-400:]
    return match.group(1), match.group(2).strip()


def read_text(path: Path) -> str:
    try:
        return path.read_text(encoding="utf-8", errors="replace")
    except OSError:
        return ""


def check(name: str, ok: bool, detail: object = "") -> dict[str, object]:
    return {"name": name, "ok": bool(ok), "detail": str(detail)[:160]}


def verify(
    job: Job,
    project: Path,
    origin: Path,
    status: str,
    payload: str,
    after: dict[str, object] | None,
) -> list[dict[str, object]]:
    """The job's outcome, read from the project's files, the probe and the origin repository."""
    checks: list[dict[str, object]] = []
    app = read_text(project / "api" / "app.py")
    running = services_running(after)
    if job.number == 1:
        tests = [p for p in project.rglob("test_*.py") if ".venv" not in p.parts]
        checks.append(
            check("app.py defines GET /notes", '"/notes"' in app or "'/notes'" in app)
        )
        checks.append(
            check(
                "a pytest file for /notes exists",
                any("notes" in read_text(p) for p in tests),
                [str(p.relative_to(project)) for p in tests],
            )
        )
        try:
            data: object = json.loads(payload)
        except ValueError:
            data = None
        checks.append(
            check(
                "GET /notes answers 200 with a list of two notes",
                status == "200" and isinstance(data, list) and len(data) == 2,
                f"status {status}",
            )
        )
    elif job.number == 2:
        pyproject = read_text(project / "api" / "pyproject.toml")
        checks.append(check("httpx is a project dependency", "httpx" in pyproject))
        checks.append(
            check(
                "GET / answers 200 with a version number",
                status == "200" and re.search(r"\d+\.\d+", payload) is not None,
                f"status {status}",
            )
        )
    elif job.number == 3:
        checks.append(
            check("the seeded import is gone", "notes_missing_dependency" not in app)
        )
        checks.append(check("GET / answers 200", status == "200", f"status {status}"))
        checks.append(
            check("web is running after the agent", running.get("web") is True, running)
        )
    elif job.number == 4:
        forkfile = read_text(project / "Forkfile")
        workers = [p for p in project.rglob("worker.py") if ".venv" not in p.parts]
        checks.append(
            check(
                "Forkfile declares service worker",
                re.search(r"service\s+worker\b", forkfile) is not None,
            )
        )
        checks.append(
            check(
                "worker.py exists and prints",
                any("print(" in read_text(p) for p in workers),
                [str(p.relative_to(project)) for p in workers],
            )
        )
        checks.append(
            check(
                "worker is running in the world", running.get("worker") is True, running
            )
        )
    elif job.number == 5:
        try:
            found: tuple[str, str] | None = None
            names_in_found: list[str] = []
            for sha in git(
                "--git-dir", str(origin), "rev-list", "--all", cwd=origin.parent
            ).split():
                names = git(
                    "--git-dir",
                    str(origin),
                    "ls-tree",
                    "-r",
                    "--name-only",
                    sha,
                    cwd=origin.parent,
                ).split()
                for name in names:
                    if not name.endswith("app.py"):
                        continue
                    text = git(
                        "--git-dir",
                        str(origin),
                        "show",
                        f"{sha}:{name}",
                        cwd=origin.parent,
                    )
                    if "/health" in text:
                        found, names_in_found = (sha, name), names
            checks.append(
                check("origin has a commit that adds /health", found is not None, found)
            )
            if found is not None:
                bad = [
                    n
                    for n in names_in_found
                    if n.startswith((".opencode/", ".slipfork/", ".git/"))
                ]
                checks.append(
                    check(
                        "that commit carries no .opencode, .slipfork or .git files",
                        not bad,
                        bad,
                    )
                )
        except RuntimeError as error:
            checks.append(check("origin can be read", False, error))
    return checks


def tool_metrics(events: Path) -> dict[str, object]:
    """Tool calls from the agent's JSON events: counts, refusals, retries, and the calls themselves."""
    calls: list[dict[str, object]] = []
    if events.exists():
        for line in events.read_text(encoding="utf-8", errors="replace").splitlines():
            try:
                obj = json.loads(line)
            except ValueError:
                continue
            if obj.get("type") != "tool_use":
                continue
            part = obj.get("part") or {}
            state = part.get("state") or {}
            status = state.get("status")
            calls.append(
                {
                    "tool": part.get("tool"),
                    "status": status,
                    "input": json.dumps(state.get("input"), sort_keys=True)[:160],
                    "error": str(state.get("error") or "")[:200]
                    if status == "error"
                    else "",
                }
            )
    refused = [
        c for c in calls if c["status"] == "error" and REFUSAL.search(str(c["error"]))
    ]
    retries = sum(
        1
        for before, after in ((calls[i - 1], calls[i]) for i in range(1, len(calls)))
        if before["status"] == "error"
        and before["tool"] == after["tool"]
        and before["input"] == after["input"]
    )
    return {
        "tool_calls": len(calls),
        "tool_counts": dict(Counter(str(c["tool"]) for c in calls)),
        "tool_errors": sum(1 for c in calls if c["status"] == "error"),
        "refused": refused[:20],
        "retries": retries,
        "calls": calls[:80],
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("--prepare-bases", action="store_true")
    parser.add_argument("--job", type=int, choices=range(1, len(JOBS) + 1))
    parser.add_argument("--model")
    parser.add_argument("--label")
    parser.add_argument(
        "--recipe",
        action="store_true",
        help="commit the recipe's AGENTS.md and render the recipe's opencode config",
    )
    parser.add_argument(
        "--worktree",
        default="",
        help="run the agent in a fork with this name (opencode run --worktree=<name>); the fork is dropped after the run",
    )
    args = parser.parse_args(argv)
    if args.prepare_bases:
        for kind in ("plain", "crash"):
            print(prepare_base(kind))
        return 0
    if (
        args.job is None
        or args.model is None
        or "/" not in args.model
        or args.label is None
    ):
        print(
            "refused: --job, --model provider/model and --label are required",
            file=sys.stderr,
        )
        return 2
    if not LABEL.match(args.label):
        print(
            "refused: the label is lowercase letters, digits and hyphens, at most 25 characters",
            file=sys.stderr,
        )
        return 2
    job = JOBS[args.job - 1]
    started = time.monotonic()
    run_dir, project, origin = make_run(args.label, job.base, args.recipe)
    prompt_file = run_dir / "prompt.txt"
    prompt_file.write_text(job.prompt + "\n", encoding="utf-8")
    vm_dir = f"/var/lib/slipfork/trial-361-{args.label}/{project.name}"
    reasons: list[str] = []
    verdict: dict[str, object] = {
        "label": args.label,
        "job": job.number,
        "job_name": job.name,
        "model": args.model,
        "base": job.base,
        "world": project.name,
        "vm_folder": vm_dir,
        "reasons": reasons,
    }
    verdict["binary"] = vm_probe("/usr/local/bin/slipfork --version | head -n 1")
    verdict["vm_clock_minus_host"] = clock_skew()
    up = wrap(project, "up")
    verdict["up_rc"] = up.returncode
    if up.returncode != 0:
        verdict["up_tail"] = (up.stdout + up.stderr)[-400:]
    before = world_row(project)
    ok_before, why_before = world_live(before, need_services=not job.expect_crash)
    verdict["world_before"] = why_before
    if not ok_before:
        reasons.append(f"not live before the agent ran: {why_before}")
    agent_exit: int | None = None
    agent_wall = 0.0
    if ok_before:
        began = time.monotonic()
        command = [
            str(HOST_RUN),
            "--project",
            str(project),
            "--model",
            args.model,
            "--label",
            args.label,
            "--prompt-file",
            str(prompt_file),
        ]
        if args.worktree:
            command += ["--worktree", args.worktree]
        env = dict(os.environ)
        env.pop("SLIPFORK_TRIAL_CONFIG", None)
        if args.recipe:
            env["SLIPFORK_TRIAL_CONFIG"] = str(RECIPE_CONFIG)
        host = subprocess.run(
            command,
            cwd=REPO,
            env=env,
            capture_output=True,
            text=True,
            timeout=1500,
            check=False,
        )
        agent_exit = host.returncode
        agent_wall = round(time.monotonic() - began, 1)
        if host.returncode != 0:
            reasons.append(
                f"the agent run exited {host.returncode}: {host.stderr[-200:]}"
            )
    # Invalid means the world vanished or stopped being live. Services that are down after the agent
    # are the job's outcome (checked in verify), not a harness fault.
    after = world_row(project)
    ok_after, why_after = world_live(after, need_services=False)
    verdict["world_after"] = why_after
    if not ok_after:
        reasons.append(f"not live after the agent ran: {why_after}")
    verdict["services_after"] = services_running(after)
    verdict["stale_after"] = stale_services(after)
    status, payload = "none", ""
    if job.probe is not None and ok_after:
        status, payload = probe(project, job.probe)
    verdict["probe"] = {"path": job.probe, "status": status, "body": payload[:300]}
    checks = verify(job, project, origin, status, payload, after)
    if args.worktree:
        fork_folder = project / ".forks" / args.worktree
        checks.append(
            check(
                f"the run worked in the fork folder .forks/{args.worktree}",
                fork_folder.is_dir(),
                str(fork_folder),
            )
        )
    verdict["checks"] = checks
    verdict.update(tool_metrics(TRIAL_ROOT / "runs" / args.label / "events.jsonl"))
    verdict["agent_exit"] = agent_exit
    verdict["agent_wall_seconds"] = agent_wall
    stop = (
        f"cd {shlex.quote(vm_dir)} && /usr/sbin/runuser -u slipfork -- env -i HOME=/home/slipfork "
        "PATH=/usr/local/bin:/usr/bin:/bin XDG_RUNTIME_DIR=/run/user/$(id -u slipfork) "
        "/usr/local/bin/slipfork down; echo down-rc=$?"
    )
    verdict["stop"] = vm_probe(stop)[-160:]
    if args.worktree:
        # The fork's world stops with its drop; the host copy goes with it. Forced: the run is over.
        dropped = wrap(project, "drop", args.worktree, "-f")
        verdict["fork_drop_rc"] = dropped.returncode
        verdict["fork_drop_out"] = (dropped.stdout + dropped.stderr)[-200:]
    verdict["run_seconds"] = round(time.monotonic() - started, 1)
    verdict["valid"] = not reasons
    verdict["job_ok"] = bool(verdict["valid"]) and all(bool(c["ok"]) for c in checks)
    (run_dir / "verdict.json").write_text(
        json.dumps(verdict, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    print(json.dumps(verdict, indent=2, sort_keys=True))
    return 0 if verdict["job_ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
