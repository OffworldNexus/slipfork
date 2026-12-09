"""Parse the reap's `reap<TAB>...` records and draw the table (dynamic widths, opt-in colour)."""

from __future__ import annotations

from dataclasses import dataclass

from do_vm.config import HarnessError


@dataclass(frozen=True, slots=True)
class ReapRow:
    """One matched entry. `action` is remove, removed, failed or skip; ages and sizes -1 = unknown."""

    action: str
    age_seconds: int
    size_bytes: int
    owner: str
    why: str
    path: str


@dataclass(frozen=True, slots=True)
class DiskUse:
    size: int
    used: int
    avail: int


@dataclass(frozen=True, slots=True)
class ReapReport:
    root: str
    applied: bool
    rows: tuple[ReapRow, ...]
    count: int
    freed: int
    before: DiskUse | None
    after: DiskUse | None
    ignored: int
    other_work: tuple[str, ...]
    stopped: str | None


def parse_reap_output(text: str, *, root: str) -> ReapReport:
    """Read the `reap<TAB>...` records; every other line is progress and is ignored."""
    rows: dict[str, ReapRow] = {}
    outcomes: dict[str, tuple[str, str]] = {}
    before: DiskUse | None = None
    after: DiskUse | None = None
    summary: tuple[str, int, int] | None = None
    ignored = 0
    other: list[str] = []
    for raw in text.splitlines():
        if not raw.startswith("reap\t"):
            continue
        fields = raw.split("\t")
        kind, args = fields[1], fields[2:]
        if kind == "row":
            action, age, size, owner, why, path = args
            rows[path] = ReapRow(action, int(age), int(size), owner, why, path)
        elif kind == "result":
            outcome, path, detail = args
            outcomes[path] = (outcome, detail)
        elif kind == "df":
            disk = DiskUse(*(int(value) for value in args[1:]))
            if args[0] == "before":
                before = disk
            else:
                after = disk
        elif kind == "summary":
            summary = (args[0], int(args[1]), int(args[2]))
        elif kind == "ignored":
            ignored = int(args[0])
        elif kind == "other":
            other.append(args[0])
    if summary is None:
        raise HarnessError(
            "reap printed no summary; next: tools/do_vm.py ssh, then re-run tools/do_vm.py reap"
        )
    stopped = next(
        (detail for outcome, detail in outcomes.values() if outcome == "stopped"), None
    )
    final = [
        _settle(row, outcomes.get(row.path), summary[0], stopped)
        for row in rows.values()
    ]
    return ReapReport(
        root=root,
        applied=summary[0] == "applied",
        rows=tuple(final),
        count=summary[1],
        freed=summary[2],
        before=before,
        after=after,
        ignored=ignored,
        other_work=tuple(other),
        stopped=stopped,
    )


def _settle(
    row: ReapRow,
    outcome: tuple[str, str] | None,
    mode: str,
    stopped: str | None,
) -> ReapRow:
    """Fold one removal outcome into its row: removed, failed, or not reached when the run stopped."""
    if outcome is None:
        if mode == "applied" and row.action == "remove":
            return _with(row, "skip", f"not reached: {stopped or 'run stopped'}")
        return row
    kind, detail = outcome
    if kind == "removed":
        return _with(row, "removed", row.why)
    if kind == "stopped":
        return _with(row, "failed", f"stopped: {detail}")
    return _with(row, "failed", detail)


def _with(row: ReapRow, action: str, why: str) -> ReapRow:
    return ReapRow(action, row.age_seconds, row.size_bytes, row.owner, why, row.path)


def human_bytes(count: int) -> str:
    if count < 0:
        return "-"
    if count < 1024:
        return f"{count} B"
    value = float(count)
    for unit in ("KiB", "MiB", "GiB"):
        value /= 1024
        if value < 1024:
            return f"{value:.1f} {unit}"
    return f"{value / 1024:.1f} TiB"


def human_age(seconds: int) -> str:
    if seconds < 0:
        return "-"
    hours = seconds // 3600
    if hours < 1:
        return f"{seconds // 60}m"
    if hours < 48:
        return f"{hours}h"
    return f"{hours // 24}d"


_GREEN = "\x1b[32m"
_RED = "\x1b[31m"
_BOLD = "\x1b[1m"
_RESET = "\x1b[0m"
_ACTION_COLUMN = 4
_ACTION_STYLE = {"remove": _GREEN, "removed": _GREEN, "failed": _RED}
_ACTION_ORDER = {"remove": 0, "removed": 0, "failed": 1, "skip": 2}
_HEADERS = ("PATH", "SIZE", "AGE", "OWNER", "ACTION", "WHY")


def _disk(use: DiskUse | None) -> str:
    if use is None:
        return "unknown"
    return (
        f"size {human_bytes(use.size)}, used {human_bytes(use.used)}, "
        f"free {human_bytes(use.avail)}"
    )


def _line(cells: list[str], widths: list[int], *, color: bool, header: bool) -> str:
    parts = []
    last = len(cells) - 1
    for index, (text, width) in enumerate(zip(cells, widths)):
        pad = "" if index == last else " " * (width - len(text))
        if color and header:
            styled = f"{_BOLD}{text}{_RESET}"
        elif color and index == _ACTION_COLUMN and text in _ACTION_STYLE:
            styled = f"{_ACTION_STYLE[text]}{text}{_RESET}"
        else:
            styled = text
        parts.append(styled + pad)
    return "  ".join(parts).rstrip()


def render_table(report: ReapReport, *, color: bool) -> str:
    """The table with widths measured on the plain text (no ANSI), then the footer lines."""
    rows = sorted(
        report.rows, key=lambda row: (_ACTION_ORDER[row.action], -row.age_seconds)
    )
    cells = [
        [
            row.path,
            human_bytes(row.size_bytes),
            human_age(row.age_seconds),
            row.owner,
            row.action,
            row.why,
        ]
        for row in rows
    ]
    out = [f"root    {report.root}  before: {_disk(report.before)}"]
    if cells:
        widths = [
            max([len(_HEADERS[column])] + [len(row[column]) for row in cells])
            for column in range(len(_HEADERS))
        ]
        out.append(_line(list(_HEADERS), widths, color=color, header=True))
        out.extend(_line(row, widths, color=color, header=False) for row in cells)
    else:
        out.append("no Slipfork scratch entries matched under ROOT")
    out.append(f"{report.ignored} entries ignored: not a Slipfork scratch name")
    if report.other_work:
        out.append(f"left alone: other work ({', '.join(report.other_work)})")
    if report.applied and report.after is not None:
        out.append(f"root    after:  {_disk(report.after)}")
    failed = sum(1 for row in report.rows if row.action == "failed")
    if failed:
        out.append(f"failed {failed} entr{'y' if failed == 1 else 'ies'}: see ACTION")
    if report.stopped:
        out.append(f"stopped: {report.stopped}")
    noun = "entry" if report.count == 1 else "entries"
    if report.applied:
        out.append(f"removed {report.count} {noun}, freed {human_bytes(report.freed)}")
    else:
        out.append(
            f"dry-run: {report.count} {noun} ({human_bytes(report.freed)}) "
            "would be removed; re-run with --apply"
        )
    return "\n".join(out)
