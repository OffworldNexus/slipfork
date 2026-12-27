#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Trial batches (#448): one command runs a set of jobs with one or more arms and models, sequentially and resumably.

    run_batch.py --arm today=packages/opencode-slipfork --arm recipe=DIR --set tune --models claude-agent/haiku
    run_batch.py --arm today=DIR --jobs t06,t15 --models claude-agent/haiku --repeats 2 --config recipe
    run_batch.py --preflight                                  (the known-good solutions, run now; no model)
    run_batch.py --smoke [--projects notes,node,go]           (no model: every check must fail on the untouched base)
    run_batch.py ... --acknowledge "<check>"                  (resume after the breaker stopped the batch)
    run_batch.py ... --plan                                   (print the labels and stop)

Before any run, the preflight (known_good.py) boots each project's known-good solution on its fresh base and runs the
same verify path: every check must pass, or no run starts. A green result is kept for the harness's digest. Runs are
interleaved rep, job, model, arm, so a batch cut by the deadline leaves whole, balanced comparisons.

Per run: prepare (host), boot (a gate hold: one `do_vm.py sync`, then up and status), agent (host; the gate is taken
per VM call, never held while a model thinks), verify (a gate hold: checks, then down and removal of the run's VM
folder). No hold starts while a lead waits for the gate (/proc/locks); a boot that yields is run again later. A
verdict that is valid is skipped on the next invocation; an invalid one is removed and run again. The agent's server
answers only if /global/health is 200 (SLIPFORK_TRIAL_SERVER, default http://127.0.0.1:4096). Each arm is a snapshot of
its plugin's src and package.json in TRIAL_ROOT/candidates/<arm>. The circuit breaker (breaker.py) stops the batch with
exit 4 when the same check fails the same way in three valid runs in a row, or three invalid runs in a row for the same
reason. One line per run; a summary at the end.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import time
import urllib.request
from collections import Counter, deque
from dataclasses import dataclass
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from breaker import Breaker, stop_message  # noqa: E402
from job_model import Job  # noqa: E402
from jobs_held import HELD, WORKTREE  # noqa: E402
from jobs_tune import TUNE  # noqa: E402
from known_good import SOLUTIONS, Solution  # noqa: E402
from known_good import digest as preflight_digest  # noqa: E402
from run_job import EXIT_YIELDED, PREFLIGHT_DIR, gate_waiters  # noqa: E402
import world_forward  # noqa: E402
from trial_projects import LABEL, PROJECTS, REPO, TRIAL_ROOT  # noqa: E402

RUN_JOB = HERE / "run_job.py"
VM_BATCH = HERE / "vm_batch.py"
CONFIG_HASH = HERE / "config_hash.sh"
CANDIDATES = TRIAL_ROOT / "candidates"
SMOKE_DIR = TRIAL_ROOT / "smoke"
PREFLIGHT_GREEN = TRIAL_ROOT / "preflight-green.json"
BREAKER_FILE = TRIAL_ROOT / "breaker.json"
ARM = re.compile(r"^[a-z0-9][a-z0-9-]{0,9}$")
ATTEMPTS = 3
EXIT_BREAKER = 4
EXIT_PREFLIGHT = 5
JOBS = {job.id: job for job in (*TUNE, *HELD, *WORKTREE)}


@dataclass(frozen=True)
class Options:
    arm: str
    plugin: str
    config: str
    sync: bool
    hold_seconds: int


@dataclass(frozen=True)
class Spec:
    label: str
    job: Job
    model: str
    rep: int
    arm: str


def log(message: str) -> None:
    print(message, flush=True)


def server_url() -> str:
    return os.environ.get("SLIPFORK_TRIAL_SERVER", "http://127.0.0.1:4096")


def env() -> dict[str, str]:
    values = dict(os.environ)
    values.setdefault("SLIPFORK_TRIAL_SERVER", server_url())
    return values


def uv(*args: str) -> list[str]:
    return ["uv", "run", "--no-project", "--script", *args]


def short_model(model: str) -> str:
    return model.rsplit("/", 1)[-1][:6]


def label_for(arm: str, job_id: str, model: str, rep: int) -> str:
    """`<arm>-<job>-<model>-r<rep>`: the run's label, the world's name and the VM folder's suffix (25 characters)."""
    if not ARM.match(arm):
        raise ValueError(
            f"arm {arm!r}: lowercase letters, digits and hyphens, at most 10 characters"
        )
    label = f"{arm}-{job_id}-{short_model(model)}-r{rep}"
    if not LABEL.match(label):
        raise ValueError(f"label {label!r} is too long or malformed")
    return label


def parse_arms(values: list[str]) -> dict[str, str]:
    """`name=plugin-dir`, repeatable: each arm is one plugin snapshot. Raises ValueError on a malformed or repeated arm."""
    arms: dict[str, str] = {}
    for value in values:
        name, sep, plugin = value.partition("=")
        if not sep or not plugin:
            raise ValueError(f"--arm {value!r}: write name=plugin-dir")
        if not ARM.match(name):
            raise ValueError(
                f"arm {name!r}: lowercase letters, digits and hyphens, at most 10 characters"
            )
        if name in arms:
            raise ValueError(f"arm {name!r} is given twice")
        arms[name] = plugin
    return arms


def decide(verdict: dict[str, object] | None) -> str:
    """run: no verdict yet. skip: a valid verdict stays, finished or not. rerun: an invalid verdict is run again."""
    if verdict is None:
        return "run"
    return "skip" if verdict.get("valid") else "rerun"


def select_jobs(set_name: str, ids: list[str], projects: list[str]) -> list[Job]:
    if ids:
        for job_id in ids:
            if job_id not in JOBS:
                raise ValueError(f"no job {job_id}")
        chosen = [JOBS[job_id] for job_id in ids]
    else:
        pool = {"tune": TUNE, "held": HELD, "worktree": WORKTREE, "all": (*TUNE, *HELD)}[set_name]
        chosen = list(pool)
    return [job for job in chosen if not projects or job.project in projects]


def plan(
    arms: list[str], jobs: list[Job], models: list[str], repeats: int
) -> list[Spec]:
    """Interleaved rep, job, model, arm: a batch cut by the deadline leaves whole, balanced comparisons."""
    return [
        Spec(label_for(arm, job.id, model, rep), job, model, rep, arm)
        for rep in range(1, repeats + 1)
        for job in jobs
        for model in models
        for arm in arms
    ]


def read_json(path: Path) -> dict[str, object] | None:
    return json.loads(path.read_text(encoding="utf-8")) if path.exists() else None


def wait_for_gate() -> None:
    while gate_waiters():
        log("a lead waits for the VM gate: no hold starts; checking again in 20s")
        time.sleep(20)


def phase(args: list[str], timeout: int = 1800) -> int:
    return subprocess.run(
        uv(str(RUN_JOB), *args), cwd=REPO, env=env(), timeout=timeout, check=False
    ).returncode


def hold(label: str, phase_args: list[str], hold_seconds: int) -> int:
    """One gate hold: vm_batch.py takes the lock for exactly this VM step. Waiting for the lock is not counted."""
    wait_for_gate()
    command = [
        *uv(str(VM_BATCH)),
        "--label",
        f"{label}-{phase_args[0]}",
        "--",
        *uv(str(RUN_JOB), *phase_args),
    ]
    try:
        return subprocess.run(
            command, cwd=REPO, env=env(), timeout=hold_seconds + 3600, check=False
        ).returncode
    except subprocess.TimeoutExpired:
        return 124


def outcome_of(verdict: dict[str, object] | None) -> str:
    if verdict is None:
        return "no verdict"
    if not verdict.get("valid"):
        return (
            "invalid: "
            + "; ".join(str(r) for r in verdict.get("reasons") or ["?"])[:160]
        )
    return "finished" if verdict.get("job_ok") else "valid, job not finished"


def execute(spec: Spec, opts: Options) -> str:
    """One run, start to verdict. Returns the outcome; 'yielded' means run it again later."""
    # the agent's world URLs carry the forward's port: a forward that died is started again before each run
    world_forward.start()
    run = TRIAL_ROOT / spec.label
    verdict = read_json(run / "verdict.json")
    action = decide(verdict)
    if action == "skip":
        return "skipped (valid verdict)"
    if run.exists():
        if (run / "state.json").exists():
            hold(
                spec.label, ["verify", "--run", spec.label], opts.hold_seconds
            )  # removes an earlier attempt's VM folder
        shutil.rmtree(run)
        shutil.rmtree(TRIAL_ROOT / "runs" / spec.label, ignore_errors=True)
    prepared = phase(
        [
            "prepare",
            "--run",
            spec.label,
            "--job",
            spec.job.id,
            "--model",
            spec.model,
            "--arm",
            opts.arm,
            "--rep",
            str(spec.rep),
            "--config",
            opts.config,
            "--plugin",
            opts.plugin,
        ]
    )
    if prepared != 0:
        return "prepare failed"
    boot_args = ["boot", "--run", spec.label, *(["--sync"] if opts.sync else [])]
    if hold(spec.label, boot_args, opts.hold_seconds) == EXIT_YIELDED:
        hold(spec.label, ["verify", "--run", spec.label], opts.hold_seconds)
        return "yielded"
    # the agent phase waits for the shared run lock (up to an hour) before its run's own limit starts
    phase(["agent", "--run", spec.label], timeout=3600 + 420 + 300)
    hold(spec.label, ["verify", "--run", spec.label], opts.hold_seconds)
    return outcome_of(read_json(run / "verdict.json"))


def snapshot(arm: str, source: Path) -> Path:
    """The arm's candidate: a copy of the plugin's src and package.json, with node_modules linked from the source."""
    target = CANDIDATES / arm
    shutil.rmtree(target, ignore_errors=True)
    (target / "src").mkdir(parents=True)
    for path in sorted((source / "src").glob("*.ts")):
        shutil.copy2(path, target / "src" / path.name)
    shutil.copy2(source / "package.json", target / "package.json")
    modules = source / "node_modules"
    if not modules.exists():
        raise RuntimeError(
            f"install the plugin's dependencies first: cd {source} && bun install --frozen-lockfile"
        )
    (target / "node_modules").symlink_to(modules.resolve())
    return target


def server_answers() -> bool:
    try:
        with urllib.request.urlopen(
            f"{server_url()}/global/health", timeout=8
        ) as response:
            return response.status == 200
    except OSError:
        return False


def config_hash() -> str:
    done = subprocess.run(
        ["bash", str(CONFIG_HASH)],
        cwd=REPO,
        capture_output=True,
        text=True,
        check=False,
    )
    return done.stdout.strip() or "unknown"


def preflight_one(solution: Solution, opts: Options) -> bool:
    """One known-good solution through the real phases: prepare (writes it), boot, verify. Every check must pass."""
    world_forward.start()
    label = f"pf-{solution.name}"
    if (TRIAL_ROOT / label).exists():
        shutil.rmtree(TRIAL_ROOT / label)
    if (
        phase(
            [
                "prepare",
                "--run",
                label,
                "--solution",
                solution.name,
                "--arm",
                "preflight",
            ]
        )
        != 0
    ):
        log(f"{label}: prepare failed")
        return False
    boot_args = ["boot", "--run", label, *(["--sync"] if opts.sync else [])]
    if hold(label, boot_args, opts.hold_seconds) == EXIT_YIELDED:
        hold(label, ["verify", "--run", label], opts.hold_seconds)
        log(f"{label}: yielded at boot; the preflight is not green, run it again")
        return False
    rc = hold(label, ["verify", "--run", label], opts.hold_seconds)
    verdict = read_json(PREFLIGHT_DIR / f"{label}.json") or {}
    ok = rc == 0 and bool(verdict.get("ok"))
    log(
        f"{label}  {solution.name} on {solution.project}/{solution.seed or 'plain'}  "
        f"live {verdict.get('boot_live')}  {'ok' if ok else 'FAILED'}"
    )
    for job, items in (verdict.get("jobs") or {}).items():  # type: ignore[union-attr]
        for check in items:  # type: ignore[attr-defined]
            mark = "pass" if check["ok"] else "FAIL"
            log(f"  {mark}  {job}  {check['check']}  ({check['detail']})")
    return ok


def preflight(opts: Options, force: bool) -> bool:
    """Every known-good solution must pass every check of its jobs. A green result is kept for this digest; a change
    to the harness, the fixtures or the solutions runs it again. `force` runs it whatever the cache says."""
    digest = preflight_digest()
    green = read_json(PREFLIGHT_GREEN)
    if not force and green and green.get("digest") == digest:
        log(f"preflight: green for this harness ({digest}), not repeated")
        return True
    results = [preflight_one(solution, opts) for solution in SOLUTIONS]
    ok = all(results)
    if ok:
        PREFLIGHT_GREEN.write_text(
            json.dumps({"digest": digest, "at": time.time()}, indent=2) + "\n",
            encoding="utf-8",
        )
    else:
        PREFLIGHT_GREEN.unlink(missing_ok=True)
    log(f"preflight: {'all green' if ok else 'FAILED: no run starts'} ({digest})")
    return ok


def run_batch(args: argparse.Namespace) -> int:
    opts = Options("preflight", "", args.config, not args.no_sync, args.hold_seconds)
    if args.preflight:
        return 0 if preflight(opts, force=True) else EXIT_PREFLIGHT
    try:
        plugins = parse_arms(args.arm)
    except ValueError as error:
        log(f"refused: {error}")
        return 2
    if not plugins:
        log(
            "refused: --arm name=plugin-dir is required (repeatable), or use --smoke or --preflight"
        )
        return 2
    models = [m for m in args.models.split(",") if m]
    if not models or any("/" not in m for m in models):
        log("refused: --models takes provider/model names, comma-separated")
        return 2
    ids = [i for i in args.jobs.split(",") if i]
    projects = [p for p in args.projects.split(",") if p]
    jobs = select_jobs(args.set, ids, projects)
    specs = plan(list(plugins), jobs, models, args.repeats)
    if args.plan:
        for spec in specs:
            log(f"{spec.label}  {spec.job.id}  {spec.model}  rep {spec.rep}")
        return 0
    breaker = Breaker(BREAKER_FILE)
    if args.acknowledge:
        if not breaker.acknowledge(args.acknowledge):
            log(f"refused: the breaker has not tripped on {args.acknowledge!r}")
            return EXIT_BREAKER
        log(f"acknowledged {args.acknowledge!r}: the breaker counts from here")
    if breaker.tripped:
        log(f"refused: {stop_message(breaker.tripped)}")
        return EXIT_BREAKER
    if not server_answers():
        log(f"server {server_url()} does not answer: no run started")
        return 3
    candidates = {
        name: snapshot(name, Path(path).resolve()) for name, path in plugins.items()
    }
    opts_by_arm = {
        name: Options(name, str(path), args.config, not args.no_sync, args.hold_seconds)
        for name, path in candidates.items()
    }
    log(
        "arms "
        + ", ".join(f"{name}={path}" for name, path in candidates.items())
        + f" config {args.config} hash {config_hash()} runs {len(specs)}"
    )
    if not preflight(opts, force=False):
        return EXIT_PREFLIGHT
    queue: deque[Spec] = deque(specs)
    attempts: Counter[str] = Counter()
    outcomes: list[tuple[str, str, float]] = []
    started = time.time()
    while queue:
        if args.deadline and time.time() >= args.deadline:
            log(f"deadline reached: {len(queue)} run(s) not started")
            break
        spec = queue.popleft()
        began = time.time()
        outcome = execute(spec, opts_by_arm[spec.arm])
        seconds = round(time.time() - began, 1)
        log(f"{spec.label}  {spec.job.id}  {spec.model}  {outcome}  {seconds}s")
        if outcome == "yielded" and attempts[spec.label] < ATTEMPTS:
            attempts[spec.label] += 1
            queue.append(spec)
            continue
        outcomes.append((spec.label, outcome, seconds))
        verdict = read_json(TRIAL_ROOT / spec.label / "verdict.json")
        if (
            verdict is not None
            and outcome != "yielded"
            and not outcome.startswith("skipped")
        ):
            stop = breaker.record(spec.label, verdict)
            if stop:
                log(stop)
                return EXIT_BREAKER
    counts = Counter(
        "finished" if o == "finished" else o.split(":")[0] for _, o, _ in outcomes
    )
    total = round(time.time() - started, 1)
    per_run = round(total / max(len(outcomes), 1), 1)
    log(
        f"summary: {len(outcomes)} run(s), {dict(counts)}, {total}s in all, {per_run}s per run"
    )
    return 0


def smoke(projects: list[str], opts: Options) -> int:
    """Boots each project's plain base and its crash base, probes every job's checks, and expects each to fail."""
    failures = 0
    SMOKE_DIR.mkdir(parents=True, exist_ok=True)
    for project in projects:
        for seed in (None, "crash"):
            world_forward.start()
            label = f"smoke-{project}-{'pl' if seed is None else 'cr'}"
            if (TRIAL_ROOT / label).exists():
                shutil.rmtree(TRIAL_ROOT / label)
            began = time.time()
            args = ["prepare", "--run", label, "--project", project, "--arm", "smoke"]
            if seed:
                args += ["--seed", seed]
            if phase(args) != 0:
                log(f"{label}: prepare failed")
                failures += 1
                continue
            boot_args = ["boot", "--run", label, *(["--sync"] if opts.sync else [])]
            if hold(label, boot_args, opts.hold_seconds) == EXIT_YIELDED:
                log(f"{label}: yielded at boot; run the smoke again")
                failures += 1
                hold(label, ["verify", "--run", label, "--smoke"], opts.hold_seconds)
                continue
            rc = hold(label, ["verify", "--run", label, "--smoke"], opts.hold_seconds)
            verdict = read_json(SMOKE_DIR / f"{label}.json") or {}
            seconds = round(time.time() - began, 1)
            ok = rc == 0 and bool(verdict.get("ok"))
            failures += 0 if ok else 1
            log(
                f"{label}  base {verdict.get('base')}  live {verdict.get('boot_live')}  "
                f"services {verdict.get('services')}  passing-on-untouched "
                f"{len(verdict.get('passing_on_untouched') or [])}  {'ok' if ok else 'FAILED'}  {seconds}s"
            )
            for line in verdict.get("passing_on_untouched") or []:
                log(f"  passes on the untouched base (a defect in the job): {line}")
            for line in verdict.get("guards_failing_on_untouched") or []:
                log(f"  guard fails on the untouched base (a defect in the job): {line}")
    log(f"smoke: {'all green' if failures == 0 else f'{failures} failure(s)'}")
    return 0 if failures == 0 else 1


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument(
        "--smoke",
        action="store_true",
        help="no model: boot the bases and probe every check",
    )
    parser.add_argument(
        "--preflight",
        action="store_true",
        help="no model: the known-good solutions, run now and not from the cache",
    )
    parser.add_argument(
        "--projects", default="", help="comma-separated: notes, node, go"
    )
    parser.add_argument(
        "--arm",
        action="append",
        default=[],
        help="name=plugin-dir: one arm, a plugin's package directory (src/ and package.json); repeatable",
    )
    parser.add_argument("--config", choices=("default", "recipe"), default="default")
    parser.add_argument(
        "--set", choices=("tune", "held", "worktree", "all"), default="tune"
    )
    parser.add_argument(
        "--jobs", default="", help="comma-separated job ids, in order (overrides --set)"
    )
    parser.add_argument("--models", default="claude-agent/haiku")
    parser.add_argument("--repeats", type=int, default=1)
    parser.add_argument(
        "--deadline",
        type=float,
        default=0.0,
        help="epoch seconds: no run starts after it",
    )
    parser.add_argument(
        "--no-sync",
        action="store_true",
        help="boots without the do_vm sync (the binary must be current)",
    )
    parser.add_argument(
        "--hold-seconds",
        type=int,
        default=480,
        help="the hold's budget; holds.log records what each held",
    )
    parser.add_argument(
        "--acknowledge",
        default="",
        help="resume after the breaker stopped the batch: the check key it named",
    )
    parser.add_argument("--plan", action="store_true")
    args = parser.parse_args(argv)
    if args.smoke:
        projects = [p for p in args.projects.split(",") if p] or list(PROJECTS)
        bad = [p for p in projects if p not in PROJECTS]
        if bad:
            log(f"refused: unknown project(s) {bad}")
            return 2
        try:
            return smoke(
                projects,
                Options("smoke", "", args.config, not args.no_sync, args.hold_seconds),
            )
        finally:
            world_forward.stop()
    try:
        return run_batch(args)
    finally:
        if not args.plan:
            world_forward.stop()


if __name__ == "__main__":
    raise SystemExit(main())
