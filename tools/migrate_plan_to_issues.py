#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""One-shot migration of the local `plan/` tree to GitHub issues (deleted with `plan/` at cutover).

    uv run --no-project tools/migrate_plan_to_issues.py --plan <repo>/plan setup     # labels + milestones + charters
    uv run --no-project tools/migrate_plan_to_issues.py --plan <repo>/plan migrate   # open nodes + open HUMAN items

Idempotent: every created issue carries a hidden `<!-- plan-node: <id> -->` (or `plan-human`)
marker, and existing ones are reused, so a re-run only fills what is missing. Only open work moves:
`done` / `superseded` nodes and closed HUMAN items stay in git history.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

REPO = "OffworldNexus/slipfork"
LABELS = {
    "kind:milestone": "3e4b9e",
    "kind:epic": "5319e7",
    "kind:task": "0052cc",
    "kind:bug": "d73a4a",
    "kind:human": "fbca04",
    "status:triage": "c5def5",
    "status:ready": "0e8a16",
    "status:active": "1d76db",
    "status:review": "a2eeef",
    "status:blocked": "b60205",
    "owner:implementer": "c2e0c6",
    "owner:writer": "c2e0c6",
    "owner:researcher": "c2e0c6",
    "owner:architect": "f9d0c4",
    "owner:expert": "f9d0c4",
    "owner:human": "fef2c0",
    "human:decision": "fef2c0",
    "human:input": "fef2c0",
    "human:review": "fef2c0",
    "area:forkfile": "bfd4f2",
    "area:world": "bfd4f2",
    "area:image": "bfd4f2",
    "area:daemon": "bfd4f2",
    "area:ingress": "bfd4f2",
    "area:cli": "bfd4f2",
    "area:ospp": "bfd4f2",
    "area:plugin": "bfd4f2",
    "area:editors": "bfd4f2",
    "area:packaging": "bfd4f2",
    "area:docs": "bfd4f2",
    "area:ci": "bfd4f2",
    "area:harness": "bfd4f2",
}
MILESTONES = {
    "M3": "M3 — Clean-sheet Slipfork 0.1.x / 0.2.0",
    "M4": "M4 — Live OSPP pairing & STP test orchestrator (0.3.0)",
    "M5": "M5 — Remote cache, slipfork-mcp & IDE integrations (0.4.0)",
}
OPEN = {"ready", "active", "blocked", "review", "proposed", "failed"}
OWNER = {
    "implementer": "implementer",
    "doc-writer": "writer",
    "designer": "writer",
    "writer": "writer",
    "researcher": "researcher",
    "architect": "architect",
    "expert": "expert",
}
AREA_BY_PATH = [
    ("crates/slipfork-forkfile", "forkfile"),
    ("crates/slipfork-lsp", "editors"),
    ("editors/", "editors"),
    ("crates/slipfork-world", "world"),
    ("crates/slipfork-image", "image"),
    ("crates/slipfork-ingress", "ingress"),
    ("crates/slipfork-ospp", "ospp"),
    ("crates/slipfork/src/daemon", "daemon"),
    ("packages/opencode-slipfork", "plugin"),
    ("packaging/", "packaging"),
    ("scripts/", "packaging"),
    (".github/", "ci"),
    ("docs/", "docs"),
    ("specs/", "docs"),
    ("README", "docs"),
    ("crates/slipfork/", "cli"),
]
HUMAN_LABEL = {"missing-input": "human:input", "release-gate": "human:review"}


def gh(*args: str, stdin: str | None = None) -> str:
    done = subprocess.run(
        ["gh", *args], input=stdin, capture_output=True, text=True, check=False
    )
    if done.returncode != 0:
        sys.exit(f"gh {' '.join(args[:3])} failed: {done.stderr.strip()}")
    return done.stdout.strip()


def frontmatter(path: Path) -> tuple[dict, str]:
    text = path.read_text(encoding="utf-8")
    _, front, body = text.split("---\n", 2)
    meta: dict = {}
    key = None
    for line in front.splitlines():
        if line.startswith("  - ") and key:
            meta.setdefault(key, []).append(line[4:].strip().strip('"'))
            continue
        k, _, v = line.partition(":")
        key, v = k.strip(), v.strip()
        if v.startswith("[") and v.endswith("]"):
            meta[key] = [x.strip().strip('"') for x in v[1:-1].split(",") if x.strip()]
        elif v:
            meta[key] = v.strip('"')
    return meta, body.replace("\\n", "\n")


def existing_markers() -> dict[str, int]:
    found: dict[str, int] = {}
    out = gh(
        "issue",
        "list",
        "-R",
        REPO,
        "--state",
        "all",
        "--limit",
        "500",
        "--json",
        "number,body",
    )
    for item in json.loads(out):
        for m in re.finditer(
            r"<!-- plan-(node|human): ([\w.-]+) -->", item["body"] or ""
        ):
            found[m.group(2)] = item["number"]
    return found


def create_issue(
    title: str, body: str, labels: list[str], milestone: str | None, parent: int | None
) -> int:
    args = [
        "issue",
        "create",
        "-R",
        REPO,
        "--title",
        title[:250],
        "--body-file",
        "-",
        "--label",
        ",".join(labels),
    ]
    if milestone:
        args += ["--milestone", milestone]
    if parent:
        args += ["--parent", str(parent)]
    return int(gh(*args, stdin=body).rsplit("/", 1)[-1])


def block(issue: int, blocker: int) -> None:
    db_id = gh("api", f"repos/{REPO}/issues/{blocker}", "--jq", ".id")
    subprocess.run(
        [
            "gh",
            "api",
            "-X",
            "POST",
            f"repos/{REPO}/issues/{issue}/dependencies/blocked_by",
            "-F",
            f"issue_id={db_id}",
        ],
        capture_output=True,
        check=False,
    )


def _clean(cell: str) -> str:
    return cell.replace("**", "").replace("<br/>", "\n")


def roadmap(plan: Path) -> dict[str, tuple[str, str, str]]:
    rows = {}
    for line in (plan / "ROADMAP.md").read_text(encoding="utf-8").splitlines():
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if len(cells) >= 4 and re.fullmatch(r"\*\*M\d\*\*", cells[0]):
            rows[cells[0].strip("*")] = (
                _clean(cells[1]),
                _clean(cells[2]),
                _clean(cells[3]),
            )
    return rows


def setup(plan: Path) -> dict[str, int]:
    have = set(
        json.loads(
            gh(
                "label",
                "list",
                "-R",
                REPO,
                "--limit",
                "200",
                "--json",
                "name",
                "--jq",
                "[.[].name]",
            )
        )
    )
    for name, color in LABELS.items():
        if name not in have:
            gh("label", "create", name, "-R", REPO, "--color", color)
    titles = json.loads(
        gh("api", f"repos/{REPO}/milestones?state=all", "--jq", "[.[].title]")
    )
    rows = roadmap(plan)
    markers = existing_markers()
    charters: dict[str, int] = {}
    for mid, title in MILESTONES.items():
        target, name, criteria = rows[mid]
        if title not in titles:
            gh(
                "api",
                f"repos/{REPO}/milestones",
                "-f",
                f"title={title}",
                "-f",
                f"description=Charter: see the kind:milestone issue. Target {target}.",
            )
        key = f"{mid}-charter"
        if key in markers:
            charters[mid] = markers[key]
            continue
        body = (
            f"<!-- plan-node: {key} -->\n## Goal\n{name}\n\n## Exit criteria\n{criteria}\n\n"
            f"## Context\nTarget: {target}. Migrated from `plan/ROADMAP.md`; its sub-issues are "
            "the milestone's epics and standalone tasks.\n"
        )
        charters[mid] = create_issue(
            f"{mid}: {name}", body, ["kind:milestone"], title, None
        )
        print(f"{mid}: charter #{charters[mid]}")
    return charters


def area_of(paths: list[str]) -> str:
    for prefix, area in AREA_BY_PATH:
        if any(p.startswith(prefix) for p in paths):
            return f"area:{area}"
    return "area:cli"


def issue_body(node_id: str, meta: dict, body: str) -> str:
    acceptance = ""
    m = re.search(r"^#\s*Acceptance\s*$(.*)", body, re.MULTILINE | re.DOTALL)
    if m:
        acceptance, body = m.group(1).strip(), body[: m.start()]
    context = re.sub(r"^# ", "### ", body.strip(), flags=re.MULTILINE)
    paths = ", ".join(f"`{p}`" for p in meta.get("paths", [])) or "(none declared)"
    return (
        f"<!-- plan-node: {node_id} -->\n## Goal\n{meta.get('title', node_id)}\n\n"
        f"## Context\nMigrated from plan node `{node_id}` (status `{meta.get('status')}`, "
        f"attempts {meta.get('attempts', 0)}).\n\n{context}\n\n## Paths\n{paths}\n\n"
        f"## Acceptance\n{acceptance or '- [ ] see Context'}\n"
    )


def migrate(plan: Path) -> None:
    charters = setup(plan)
    markers = existing_markers()
    nodes = {}
    for path in sorted((plan / "nodes").rglob("NODE.md")):
        meta, body = frontmatter(path)
        nodes[meta["id"]] = (meta, body, path)
    open_ids = [
        i
        for i, (m, _, _) in nodes.items()
        if m.get("status") in OPEN
        and m.get("kind") != "milestone"
        and i[:2] in charters
    ]
    created: dict[str, int] = {}
    for node_id in sorted(open_ids, key=lambda i: (i.count("."), i)):
        meta, body, path = nodes[node_id]
        parent_id = path.parent.parent.name
        parent = (
            created.get(parent_id) or markers.get(parent_id) or charters[node_id[:2]]
        )
        if node_id in markers:
            created[node_id] = markers[node_id]
            continue
        has_open_children = any(c.startswith(node_id + ".") for c in open_ids)
        kind = "epic" if meta.get("kind") == "epic" or has_open_children else "task"
        status = {
            "active": "ready",
            "review": "ready",
            "failed": "ready",
            "proposed": "triage",
        }.get(meta["status"], meta["status"])
        labels = [
            f"kind:{kind}",
            f"status:{status}",
            f"owner:{OWNER.get(meta.get('owner'), 'implementer')}",
            area_of(meta.get("paths", [])),
        ]
        created[node_id] = create_issue(
            meta.get("title", node_id),
            issue_body(node_id, meta, body),
            labels,
            MILESTONES[node_id[:2]],
            parent,
        )
        print(f"{node_id} -> #{created[node_id]} ({kind}, {status})")
    for node_id in open_ids:
        for dep in nodes[node_id][0].get("depends_on", []):
            if dep in created:
                block(created[node_id], created[dep])
    # Open HUMAN.md items become the owner's inbox.
    human = (plan / "HUMAN.md").read_text(encoding="utf-8")
    for m in re.finditer(
        r"^## (H-\d+) \[open\] \[([\w-]+)\](?: \(node ([\w.]+)\))?\n(.*?)(?=^## H-|\Z)",
        human,
        re.MULTILINE | re.DOTALL,
    ):
        hid, kind, node, text = m.groups()
        if hid in markers:
            continue
        label = HUMAN_LABEL.get(kind, "human:decision")
        body = (
            f"<!-- plan-human: {hid} -->\nMigrated from `plan/HUMAN.md` {hid} "
            f"({kind}, node `{node}`).\n\n{text.strip()}\n\nAnswer here as a comment; the "
            "conductor applies it.\n"
        )
        first = re.sub(
            r"\s+", " ", re.sub(r"^- asked:.*$", "", text, flags=re.MULTILINE)
        ).strip()[:90]
        number = create_issue(
            f"{hid} ({kind}): {first}",
            body,
            ["kind:human", "owner:human", label],
            MILESTONES.get((node or "")[:2]),
            None,
        )
        print(f"{hid} -> #{number} ({label})")
        target = created.get(node or "")
        if target and kind != "release-gate":
            block(target, number)
            gh(
                "issue",
                "edit",
                str(target),
                "-R",
                REPO,
                "--remove-label",
                "status:ready",
                "--add-label",
                "status:blocked",
            )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--plan", type=Path, required=True)
    parser.add_argument("step", choices=["setup", "migrate"])
    args = parser.parse_args()
    (setup if args.step == "setup" else migrate)(args.plan)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
