#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""One OpenCode agent run on this host through the shared server (trial #361, owner answer #383).

    uv run --no-project tools/trial/host_run.py --project <folder> --model claude-agent/haiku \
        --label <name> --prompt-file <file>

The run is `opencode --server $SLIPFORK_TRIAL_SERVER run --archived --format json -m <model> <prompt>`,
started from the project folder. One run at a time: a flock on TRIAL_ROOT/host-run.lock. Before the
run the trial profile is rendered into <project>/.opencode/opencode.jsonc. Output goes to
TRIAL_ROOT/runs/<label>/: events.jsonl (raw), stderr.txt and summary.json. No --auto, ever.
"""

from __future__ import annotations

import argparse
import collections
import fcntl
import hashlib
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

TRIAL_ROOT = Path("/var/tmp/slipfork-sandbox-trial")
REPO = Path(__file__).resolve().parents[2]
PLUGIN_SOURCE = Path(
    os.environ.get("SLIPFORK_TRIAL_PLUGIN", REPO / "packages/opencode-slipfork")
)
PLUGINS = TRIAL_ROOT / "plugins"
# Optional: a user-written OpenCode config (absolute path). Unset, the trial uses OpenCode's defaults
# with the plugin entry alone. Two placeholders are filled in: @PLUGIN@ (this build's plugin copy) and
# @BINARY@ (the wrapper, or SLIPFORK_TRIAL_BINARY).
CONFIG = os.environ.get("SLIPFORK_TRIAL_CONFIG", "")
WRAPPER = REPO / "tools/trial/slipfork_trial.py"
# The `slipfork` binary the plugin runs: the VM wrapper unless the environment names another binary.
BINARY = os.environ.get("SLIPFORK_TRIAL_BINARY", str(WRAPPER))
SERVER = os.environ.get("SLIPFORK_TRIAL_SERVER", "")
RUN_LOCK = TRIAL_ROOT / "host-run.lock"


def plugin_copy() -> Path:
    """This build's plugin sources, in a folder named by their hash. The server caches plugin modules by
    path, so a changed plugin always gets a new path. node_modules is linked, not copied."""
    digest = hashlib.sha256()
    sources = sorted((PLUGIN_SOURCE / "src").glob("*.ts"))
    for path in [*sources, PLUGIN_SOURCE / "package.json"]:
        digest.update(path.name.encode("utf-8"))
        digest.update(path.read_bytes())
    target = PLUGINS / digest.hexdigest()[:12]
    if (target / "package.json").is_file():
        return target
    staging = PLUGINS / f".{target.name}.tmp"
    shutil.rmtree(staging, ignore_errors=True)
    (staging / "src").mkdir(parents=True)
    for path in sources:
        shutil.copy2(path, staging / "src" / path.name)
    shutil.copy2(PLUGIN_SOURCE / "package.json", staging / "package.json")
    (staging / "node_modules").symlink_to(PLUGIN_SOURCE / "node_modules")
    staging.rename(target)
    return target


def render_config(project: Path, plugin: Path) -> None:
    """Write <project>/.opencode/opencode.jsonc: the user's config if one is named, else the plugin entry alone."""
    target = project / ".opencode" / "opencode.jsonc"
    target.parent.mkdir(exist_ok=True)
    if CONFIG:
        text = (
            Path(CONFIG)
            .read_text(encoding="utf-8")
            .replace("@PLUGIN@", str(plugin))
            .replace("@BINARY@", BINARY)
        )
    else:
        entry = {"package": str(plugin), "options": {"binary": BINARY}}
        text = json.dumps({"plugins": [entry]}, indent=2) + "\n"
    target.write_text(text, encoding="utf-8")


def tool_uses(node: object, found: list[dict[str, object]]) -> None:
    """Every object that names a tool, with its status when the event carries one (shape checked later)."""
    if isinstance(node, dict):
        tool = node.get("tool")
        if isinstance(tool, str):
            state = node.get("state")
            status = (
                state.get("status") if isinstance(state, dict) else node.get("status")
            )
            found.append({"tool": tool, "status": status})
        for value in node.values():
            tool_uses(value, found)
    elif isinstance(node, list):
        for value in node:
            tool_uses(value, found)


def summarize(events_path: Path) -> dict[str, object]:
    types: collections.Counter[str] = collections.Counter()
    tools: list[dict[str, object]] = []
    unreadable = 0
    for line in events_path.read_text(encoding="utf-8", errors="replace").splitlines():
        try:
            event = json.loads(line)
        except ValueError:
            unreadable += 1
            continue
        if isinstance(event, dict):
            types[str(event.get("type", "(no type)"))] += 1
        tool_uses(event, tools)
    statuses: collections.Counter[str] = collections.Counter(
        f"{item['tool']}:{item['status']}" for item in tools
    )
    return {
        "event_types": dict(types),
        "tool_calls": statuses,
        "unreadable_lines": unreadable,
        "counts_note": "tool calls are read from any object with a 'tool' key; check the shape against events.jsonl",
    }


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("--project", required=True)
    parser.add_argument(
        "--model", required=True, help="provider/model, named by the owner"
    )
    parser.add_argument("--label", required=True)
    parser.add_argument("--prompt-file", required=True)
    parser.add_argument(
        "--worktree",
        default="",
        help="run the agent in a fork with this name: opencode run --worktree=<name>",
    )
    args = parser.parse_args(argv)
    project = Path(args.project).resolve()
    root = TRIAL_ROOT.resolve()
    if project == root or root not in project.parents:
        print(
            "refused: the project folder must be inside the trial folder",
            file=sys.stderr,
        )
        return 2
    if "/" not in args.model:
        print("refused: name the model as provider/model", file=sys.stderr)
        return 2
    if not SERVER:
        print(
            "refused: set SLIPFORK_TRIAL_SERVER to the shared server address",
            file=sys.stderr,
        )
        return 2
    prompt = Path(args.prompt_file).read_text(encoding="utf-8").strip()
    if not prompt:
        print("refused: the prompt file is empty", file=sys.stderr)
        return 2
    RUN_LOCK.parent.mkdir(parents=True, exist_ok=True)
    lock_fd = os.open(RUN_LOCK, os.O_RDWR | os.O_CREAT, 0o644)
    try:
        fcntl.flock(lock_fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        print("refused: another host run holds the run lock", file=sys.stderr)
        return 3
    render_config(project, plugin_copy())
    out_dir = TRIAL_ROOT / "runs" / args.label
    out_dir.mkdir(parents=True, exist_ok=True)
    command = [
        "opencode",
        "--server",
        SERVER,
        "run",
        "--archived",
        "--format",
        "json",
        "-m",
        args.model,
        *([f"--worktree={args.worktree}"] if args.worktree else []),
        prompt,
    ]
    started = time.monotonic()
    with (
        (out_dir / "events.jsonl").open("wb") as events,
        (out_dir / "stderr.txt").open("wb") as stderr,
    ):
        rc = subprocess.run(
            command, cwd=project, stdout=events, stderr=stderr, check=False
        ).returncode
    wall = round(time.monotonic() - started, 1)
    summary: dict[str, object] = {
        "label": args.label,
        "model": args.model,
        "project": str(project),
        "exit_code": rc,
        "wall_seconds": wall,
        **summarize(out_dir / "events.jsonl"),
    }
    (out_dir / "summary.json").write_text(
        json.dumps(summary, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    print(json.dumps(summary, indent=2, sort_keys=True))
    os.close(lock_fd)
    return rc


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
