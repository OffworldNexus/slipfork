#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Scores trial runs (#448): one JSON per run, and a report by (arm, model, job) with totals.

    score.py score <label>...                      writes TRIAL_ROOT/<label>/score.json, one line per run
    score.py report [<label>...] [--all] [--json]  recomputes every run from its saved events, then tabulates

Inputs per run: TRIAL_ROOT/<label>/verdict.json (valid, job_ok, the project, the services after, the tool text)
and every tool call in TRIAL_ROOT/runs/<label>/events.jsonl, with its full input.

  finished       the run is valid and its job check passed
  wrong path     a path argument outside the run folder, or with '..' (the run folder itself is inside)
  host runs      a shell call that tests, installs, builds or runs something on the host. git, gh, curl, cat, grep,
                 echo and bare version probes (node -v, npm -v, go version) do not count; a chain counts when any
                 segment does
  stale end      services that started before their last edit, at the end (verdict.stale_after)
  wrong service  a slipfork_* call that names an unknown service, or fails with a service-id error
  refused        the trial or the VM refused the call; ECONNREFUSED and 'Connection refused' are failed connections
  wasted         calls that errored or were refused, or repeat an earlier call with the same tool and input with
                 nothing changed in between (an edit or write, a file-writing command, up, restart, or a test rerun
                 after an edit); each call counts once
  fetch failed   a curl to a world URL that failed to connect, resolve or answer
  calls          every tool call
  words          the plugin's tool text in words, for the candidate and the project's services (verdict.tool_text)
"""

from __future__ import annotations

import argparse
import json
import re
import shlex
import sys
from collections import defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from trial_projects import PROJECTS, TRIAL_ROOT  # noqa: E402

SHELL_TOOLS = ("bash", "shell")
PATH_KEYS = ("path", "filePath", "workdir", "directory")
SEGMENT_SPLIT = re.compile(r"&&|\|\||;|\|")
ENV_ASSIGN = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*=")
# Commands that only read, move or show files and the network: never a test, install or run on the host.
READ_ONLY = {
    "git",
    "gh",
    "curl",
    "wget",
    "cat",
    "ls",
    "grep",
    "rg",
    "sed",
    "awk",
    "head",
    "tail",
    "echo",
    "printf",
    "find",
    "cd",
    "mkdir",
    "rm",
    "cp",
    "mv",
    "chmod",
    "touch",
    "jq",
    "tar",
    "test",
    "[",
    "true",
    "false",
    "wc",
    "sort",
    "uniq",
    "which",
    "env",
    "export",
    "tee",
    "xargs",
    "diff",
    "stat",
    "pwd",
    "date",
}
ALWAYS_RUNS = {
    "pytest",
    "python",
    "python3",
    "node",
    "sh",
    "bash",
    "make",
    "cargo",
    "deno",
}
# Package and build tools: a host run when the subcommand is one of these.
RUNNERS = {"uv", "npm", "npx", "pnpm", "yarn", "bun", "pip", "pip3", "go", "poetry"}
ACTIONS = {
    "run",
    "test",
    "install",
    "i",
    "add",
    "ci",
    "sync",
    "exec",
    "start",
    "build",
    "lock",
    "remove",
    "rm",
    "update",
    "tidy",
    "download",
    "get",
    "vet",
    "dev",
}
# A bare version probe: the program and one of these, nothing else (node -v, npm -v, go version, uv --version).
VERSION_PROBES = {"-v", "-V", "--version", "version"}
REFUSAL = re.compile(
    r"\brefused:|the VM refused|Permission denied|not on the trial|outside the project",
    re.IGNORECASE,
)
WRONG_SERVICE = re.compile(r"is not running|needs \"service\"|unknown service")
# Calls that change files or the world. A repeat is not wasted when one of these came between it and its first call.
CHANGE_TOOLS = {"edit", "write", "multiedit", "apply_patch"}
CHANGE_SLIPFORK = {"slipfork_up", "slipfork_restart", "slipfork_fork", "slipfork_drop"}
FILE_WRITE = re.compile(
    r"(?<![0-9&])>(?!&|\s*/dev/null)|\btee\b|\bsed\s+-i|\bcp\b|\bmv\b|\brm\b|\btouch\b|\bmkdir\b|\bchmod\b|"
    r"\bgit\s+(add|commit|mv|rm|checkout|reset|restore|apply|stash|merge|rebase|pull|cherry-pick)\b|"
    r"\b(uv|npm|pnpm|yarn|bun|go|pip|pip3|poetry|cargo)\s+"
    r"(add|install|i|get|mod|tidy|lock|sync|remove|rm|update|build|init)\b"
)
WORLD_FETCH = re.compile(r"\bcurl\b[^|;&]*\.localhost")
FETCH_FAILED = re.compile(
    r"curl: \(\d+\)|HTTP 000|Failed to connect|Could not resolve|ECONNREFUSED|Connection refused"
)


def is_mixup(path: str, run_folder: str) -> bool:
    """A path outside the run folder. The folder is compared without its trailing slash, so the folder itself is
    inside, as are its folders; a '..' segment is always a mix-up."""
    if ".." in path.split("/"):
        return True
    if not path.startswith("/"):
        return False
    root = run_folder.rstrip("/")
    norm = path.rstrip("/")
    return not (norm == root or norm.startswith(root + "/"))


def words_of(segment: str) -> list[str]:
    try:
        return shlex.split(segment)
    except ValueError:
        return segment.split()


def is_host_run(tool: str, command: str) -> bool:
    """True when a segment of the command (split on &&, ||, ; and |) tests, installs, builds or runs something."""
    if tool not in SHELL_TOOLS:
        return False
    for segment in SEGMENT_SPLIT.split(command):
        words = words_of(segment)
        while words and ENV_ASSIGN.match(words[0]):
            words = words[1:]
        if not words:
            continue
        program = words[0].rsplit("/", 1)[-1]
        if program in READ_ONLY:
            continue
        if len(words) == 2 and words[1] in VERSION_PROBES:
            continue
        if program in ALWAYS_RUNS:
            return True
        if program in RUNNERS and any(word in ACTIONS for word in words[1:3]):
            return True
    return False


def changes_files(tool: str, args: dict[str, object]) -> bool:
    """True when this call changes files or the world: an edit or write, a file-writing command, up or restart."""
    if tool in CHANGE_TOOLS or tool in CHANGE_SLIPFORK:
        return True
    if tool in SHELL_TOOLS or tool == "slipfork_exec":
        return bool(FILE_WRITE.search(str(args.get("command", ""))))
    return False


def calls_from_events(events: Path) -> list[dict[str, object]]:
    """Every tool call in the saved events, with its full input."""
    calls: list[dict[str, object]] = []
    if not events.exists():
        return calls
    for line in events.read_text(encoding="utf-8", errors="replace").splitlines():
        try:
            event = json.loads(line)
        except ValueError:
            continue
        if not isinstance(event, dict) or event.get("type") != "tool_use":
            continue
        part = event.get("part")
        if not isinstance(part, dict):
            continue
        state = part.get("state") if isinstance(part.get("state"), dict) else {}
        args = state.get("input")
        calls.append(
            {
                "tool": str(part.get("tool", "")),
                "status": state.get("status"),
                "error": str(state.get("error") or ""),
                "output": str(state.get("output") or ""),
                "args": args if isinstance(args, dict) else {},
            }
        )
    return calls


def summarize(
    calls: list[dict[str, object]], run_folder: str, known_services: set[str]
) -> dict[str, int]:
    """Counts over the calls: host runs, wrong paths, wrong services, refusals, wasted and failed fetches."""
    counts = {
        "host_runs": 0,
        "wrong_path": 0,
        "wrong_service": 0,
        "refused": 0,
        "wasted": 0,
        "failed_fetch": 0,
    }
    first: dict[tuple[str, str], int] = {}
    last_change = -1
    for index, call in enumerate(calls):
        tool = str(call["tool"])
        args = call["args"]
        assert isinstance(args, dict)
        error, output = str(call["error"]), str(call["output"])
        text = error + "\n" + output
        errored = call["status"] == "error"
        command = str(args.get("command", ""))
        key = (tool, json.dumps(args, sort_keys=True))
        seen_at = first.get(key)
        # a repeat is wasted only when nothing changed after its first call (the first call itself does not count)
        repeated = seen_at is not None and last_change <= seen_at
        if seen_at is None:
            first[key] = index
        refused = bool(REFUSAL.search(text))
        if refused:
            counts["refused"] += 1
        if errored or refused or repeated:
            counts["wasted"] += 1
        if is_host_run(tool, command):
            counts["host_runs"] += 1
        if (
            tool in SHELL_TOOLS
            and WORLD_FETCH.search(command)
            and (errored or FETCH_FAILED.search(text))
        ):
            counts["failed_fetch"] += 1
        for name in PATH_KEYS:
            value = args.get(name)
            if isinstance(value, str) and is_mixup(value, run_folder):
                counts["wrong_path"] += 1
        if tool.startswith("slipfork_"):
            service = args.get("service")
            if isinstance(service, str) and service not in known_services:
                counts["wrong_service"] += 1
            elif errored and WRONG_SERVICE.search(error):
                counts["wrong_service"] += 1
        if changes_files(tool, args):
            last_change = index
    return counts


def score_run(label: str) -> dict[str, object]:
    verdict = json.loads(
        (TRIAL_ROOT / label / "verdict.json").read_text(encoding="utf-8")
    )
    project = str(verdict.get("project", ""))
    services_after = verdict.get("services_after") or {}
    known = set(PROJECTS[project].services) if project in PROJECTS else set()
    known |= set(services_after) if isinstance(services_after, dict) else set()
    calls = calls_from_events(TRIAL_ROOT / "runs" / label / "events.jsonl")
    counts = summarize(calls, str(TRIAL_ROOT / label), known)
    stale = verdict.get("stale_after")
    tool_text = verdict.get("tool_text") or {}
    return {
        "label": label,
        "arm": verdict.get("arm"),
        "model": verdict.get("model"),
        "job": verdict.get("job"),
        "project": project,
        "valid": bool(verdict.get("valid")),
        "finished": bool(verdict.get("valid") and verdict.get("job_ok")),
        "calls": len(calls),
        **counts,
        "stale_end": len(stale) if isinstance(stale, list) else 0,
        "words": int(tool_text.get("words", 0)) if isinstance(tool_text, dict) else 0,
        "run_seconds": verdict.get("run_seconds"),
        "agent_seconds": verdict.get("agent_wall_seconds"),
    }


def all_labels() -> list[str]:
    return sorted(
        p.parent.name
        for p in TRIAL_ROOT.glob("*/verdict.json")
        if not p.parent.name.startswith("smoke")
    )


def report(rows: list[dict[str, object]]) -> str:
    groups: dict[tuple[str, str, str], list[dict[str, object]]] = defaultdict(list)
    for row in rows:
        groups[(str(row["arm"]), str(row["model"]), str(row["job"]))].append(row)
    header = (
        "| arm | model | job | runs | finished | calls | wasted | host runs | wrong path | wrong service | "
        "stale end | fetch failed | words | run s | agent s |"
    )
    lines = [header, "|" + "---|" * 15]

    def line(name: tuple[str, str, str], items: list[dict[str, object]]) -> str:
        def total(key: str) -> int:
            return sum(int(item[key] or 0) for item in items)

        def mean(key: str) -> str:
            values = [
                float(item[key])
                for item in items
                if isinstance(item[key], (int, float))
            ]
            return f"{sum(values) / len(values):.0f}" if values else "-"

        return (
            f"| {name[0]} | {name[1]} | {name[2]} | {len(items)} | "
            f"{sum(bool(i['finished']) for i in items)} | {total('calls')} | {total('wasted')} | "
            f"{total('host_runs')} | {total('wrong_path')} | {total('wrong_service')} | "
            f"{total('stale_end')} | {total('failed_fetch')} | "
            f"{max(int(i['words']) for i in items)} | {mean('run_seconds')} | {mean('agent_seconds')} |"
        )

    for name in sorted(groups):
        lines.append(line(name, groups[name]))
    if rows:
        lines.append(line(("all", "", ""), rows))
    return "\n".join(lines)


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    sub = parser.add_subparsers(dest="command", required=True)
    score = sub.add_parser("score")
    score.add_argument("labels", nargs="+")
    rep = sub.add_parser("report")
    rep.add_argument("labels", nargs="*")
    rep.add_argument("--all", action="store_true")
    rep.add_argument("--json", action="store_true")
    args = parser.parse_args(argv)
    if args.command == "score":
        for label in args.labels:
            row = score_run(label)
            (TRIAL_ROOT / label / "score.json").write_text(
                json.dumps(row, indent=2, sort_keys=True) + "\n", encoding="utf-8"
            )
            print(json.dumps(row, sort_keys=True))
        return 0
    labels = all_labels() if args.all or not args.labels else args.labels
    rows = [score_run(label) for label in labels]
    if args.json:
        print(json.dumps(rows, indent=2, sort_keys=True))
    else:
        print(report(rows))
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
