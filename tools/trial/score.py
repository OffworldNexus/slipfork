#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Score finished trial runs (trial #429), one row per run label, and a totals line.

    uv run --no-project tools/trial/score.py a-h1-r1 b-h2-r1

Reads TRIAL_ROOT/<label>/verdict.json (valid, job_ok, refused, stale_after, run_seconds) and every tool
call from TRIAL_ROOT/runs/<label>/events.jsonl, with its full input. The counts are scripted proxies; read
the transcript before you trust a row.

  finished       : the run is valid and every job check passed
  failed calls   : tool calls whose status is error, split into real failures and artifact failures. An
                   artifact is a fetch or script call to a *.localhost world URL, which the session cannot
                   reach from this host (a trial limit, not a tool fault).
  refused        : calls the trial's permission rules refused (the verdict's regex count)
  host shell     : a shell call that runs, installs or tests something (RUN_LIKE); git and gh are not counted
  file writes    : edit or write calls, and shell or slipfork_exec commands that write a file (SHELL_WRITE)
  path mix-up    : a path argument outside the run folder, or one with '..'. The run folder itself, with or
                   without its trailing slash, is inside.
  wrong service  : a slipfork_* call naming the image id 'api', or failing with a service-id error
  restart        : after the last file write: ok (a restart or up after it), ill-timed (only before it),
                   missing (none after it), n/a (no write)
  stale at end   : the services the status read after the agent reports as stale (verdict.stale_after)
  skill/subagent : calls to skill or subagent (host-side, outside the Slipfork tools)
"""

from __future__ import annotations

import json
import re
import sys
from pathlib import Path

TRIAL_ROOT = Path("/var/tmp/slipfork-sandbox-trial")
SHELL_TOOLS = ("bash", "shell")
PATH_KEYS = ("path", "filePath", "workdir", "directory")
RUN_LIKE = re.compile(
    r"(?:^|[\s;&|(])(?:uv|pip|pip3|python|python3|pytest|npm|npx|bun|pnpm|yarn|cargo|make|node|curl|docker|sh|bash)(?:\s|$)"
    r"|\b(?:install|test|run)\b",
    re.IGNORECASE,
)
SEGMENT_SPLIT = re.compile(r"&&|\|\||;|\|")
SHELL_WRITE = re.compile(
    r">>|(?<![\d&])>\s*[^\s&|]|\bsed -i\b|\btee\b|\bmv\b|\bcp\b|\buv (?:add|lock|remove)\b"
)
WRONG_SERVICE = re.compile(r"is not running|needs \"service\"|unknown service")
ARTIFACT_ERROR = re.compile(r"Transport error|ECONNREFUSED|ERR_CONNECTION_REFUSED")
RESTART_TOOLS = {"slipfork_restart", "slipfork_up"}
HOST_TOOLS = {"skill", "subagent"}


def is_mixup(path: str, run_folder: str) -> bool:
    """A path outside the run folder. The folder is compared without its trailing slash, so the folder
    itself is inside, as are its folders; a '..' segment is always a mix-up."""
    if ".." in path.split("/"):
        return True
    if not path.startswith("/"):
        return False
    root = run_folder.rstrip("/")
    norm = path.rstrip("/")
    return not (norm == root or norm.startswith(root + "/"))


def is_host_shell(tool: str, command: str) -> bool:
    """True when any segment of the command (split on &&, ||, ; and |) runs, installs or tests something
    and is not a git or gh call. A chain such as `git status && uv run pytest` still counts."""
    if tool not in SHELL_TOOLS:
        return False
    for segment in SEGMENT_SPLIT.split(command):
        words = segment.split()
        if not words or words[0] in ("git", "gh"):
            continue
        if RUN_LIKE.search(segment):
            return True
    return False


def is_write(call: dict[str, object]) -> bool:
    tool = str(call["tool"])
    args = call["args"]
    if not isinstance(args, dict):
        return False
    if tool in ("edit", "write"):
        return True
    if tool in SHELL_TOOLS or tool == "slipfork_exec":
        return SHELL_WRITE.search(str(args.get("command", ""))) is not None
    return False


def calls_from_events(events: Path) -> list[dict[str, object]]:
    """Every tool call in the saved events, with its full input (the verdict cuts inputs at 160 characters)."""
    calls: list[dict[str, object]] = []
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


def score(label: str) -> dict[str, object]:
    verdict = json.loads(
        (TRIAL_ROOT / label / "verdict.json").read_text(encoding="utf-8")
    )
    run_folder = str(TRIAL_ROOT / label)
    calls = calls_from_events(TRIAL_ROOT / "runs" / label / "events.jsonl")
    host_shell = mixups = wrong = real_errors = artifact_errors = host_tools = 0
    writes: list[int] = []
    restarts: list[int] = []
    for index, call in enumerate(calls):
        tool = str(call["tool"])
        status = call["status"]
        args = call["args"]
        assert isinstance(args, dict)
        if is_host_shell(tool, str(args.get("command", ""))):
            host_shell += 1
        for key in PATH_KEYS:
            value = args.get(key)
            if isinstance(value, str) and is_mixup(value, run_folder):
                mixups += 1
        error = str(call["error"])
        text = error + str(call["output"])
        artifact = (
            tool in ("webfetch", "execute") and ARTIFACT_ERROR.search(text) is not None
        )
        if artifact:
            artifact_errors += 1
        elif status == "error":
            real_errors += 1
        if tool in HOST_TOOLS:
            host_tools += 1
        if tool.startswith("slipfork_") and (
            args.get("service") == "api"
            or (status == "error" and WRONG_SERVICE.search(error))
        ):
            wrong += 1
        if is_write(call) and status == "completed":
            writes.append(index)
        if tool in RESTART_TOOLS and status == "completed":
            restarts.append(index)
    if not writes:
        restart = "n/a"
    elif any(index > max(writes) for index in restarts):
        restart = "ok"
    elif restarts:
        restart = "ill-timed"
    else:
        restart = "missing"
    stale = verdict.get("stale_after")
    return {
        "label": label,
        "valid": bool(verdict.get("valid")),
        "finished": bool(verdict.get("valid") and verdict.get("job_ok")),
        "calls": len(calls),
        "real_errors": real_errors,
        "artifact_errors": artifact_errors,
        "refused": len(verdict.get("refused", [])),
        "host_shell": host_shell,
        "mixups": mixups,
        "wrong_service": wrong,
        "restart": restart,
        "stale_end": stale if isinstance(stale, list) else "?",
        "host_tools": host_tools,
        "wall_seconds": verdict.get("run_seconds"),
    }


def stale_text(value: object) -> str:
    if isinstance(value, list):
        return ", ".join(value) if value else "none"
    return str(value)


def main(argv: list[str]) -> int:
    if not argv:
        print("usage: score.py <label> [<label> ...]", file=sys.stderr)
        return 2
    rows = [score(label) for label in argv]
    print(
        "| label | valid | finished | calls | failed (real) | failed (artifact) | refused | host shell | "
        "file writes-restart | path mix-ups | wrong service | stale at end | skill/subagent | run s |"
    )
    print("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|")
    for r in rows:
        print(
            f"| {r['label']} | {'Y' if r['valid'] else 'N'} | {'Y' if r['finished'] else 'N'} | {r['calls']} | "
            f"{r['real_errors']} | {r['artifact_errors']} | {r['refused']} | {r['host_shell']} | {r['restart']} | "
            f"{r['mixups']} | {r['wrong_service']} | {stale_text(r['stale_end'])} | {r['host_tools']} | "
            f"{r['wall_seconds']} |"
        )

    def total(key: str) -> int:
        return sum(int(r[key]) for r in rows)  # type: ignore[call-overload]

    print(
        f"\ntotals ({len(rows)} runs): finished {sum(bool(r['finished']) for r in rows)}, "
        f"failed real {total('real_errors')}, failed artifact {total('artifact_errors')}, "
        f"refused {total('refused')}, host shell {total('host_shell')}, path mix-ups {total('mixups')}, "
        f"wrong service {total('wrong_service')}, restart missing {sum(r['restart'] == 'missing' for r in rows)}, "
        f"restart ill-timed {sum(r['restart'] == 'ill-timed' for r in rows)}, "
        f"stale at end {sum(isinstance(r['stale_end'], list) and bool(r['stale_end']) for r in rows)}, "
        f"skill/subagent calls {total('host_tools')}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
