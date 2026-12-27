"""The batch's circuit breaker (#448): it stops a batch that is broken rather than slow, so a broken checker or harness
does not spend the night. Three valid runs in a row in which the same check fails the same way trip it, and so do three
invalid runs in a row for the same reason.

A check's way is its kind and the start of its detail (`http: status 0`), not its target, so one broken checker stops
the batch whichever job meets it first. Valid runs count only as an unbroken run: an invalid run starts the valid count
again, and a valid run starts the invalid count again. A tripped breaker stops the batch and says what to do; the batch
resumes once `--acknowledge <key>` clears it.
"""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

TRIP = 3


def check_key(check: dict[str, Any]) -> str:
    """The check's kind and the way it failed, without its target: `http: status 0`."""
    kind = str(check["check"]).split(" ", 1)[0]
    way = str(check.get("detail", "")).split(":", 1)[0]
    return f"{kind}: {way}"


def reason_key(verdict: dict[str, Any]) -> str:
    """The first reason of an invalid run, without its detail: `not live after the agent ran`."""
    reasons = verdict.get("reasons") or ["no reason recorded"]
    return str(reasons[0]).split(":", 1)[0]


def stop_message(tripped: dict[str, Any]) -> str:
    labels = ", ".join(str(label) for label in tripped["labels"])
    if tripped["kind"] == "check":
        what = (
            f"check '{tripped['key']}' (e.g. {tripped['example']}) failed the same way "
            f"in {TRIP} valid runs in a row"
        )
    else:
        what = f"{TRIP} invalid runs in a row for the same reason '{tripped['key']}'"
    return (
        f"breaker: {what}: {labels}. The batch stopped. Look at those runs, then resume with "
        f'--acknowledge "{tripped["key"]}"'
    )


class Breaker:
    """The streaks, kept on disk so a resumed batch counts on from where it stopped."""

    def __init__(self, path: Path) -> None:
        self.path = path
        data: dict[str, Any] = (
            json.loads(path.read_text(encoding="utf-8")) if path.exists() else {}
        )
        self.valid: list[dict[str, Any]] = data.get("valid", [])
        self.invalid: list[dict[str, Any]] = data.get("invalid", [])
        self.tripped: dict[str, Any] | None = data.get("tripped")

    def save(self) -> None:
        self.path.parent.mkdir(parents=True, exist_ok=True)
        data = {"valid": self.valid, "invalid": self.invalid, "tripped": self.tripped}
        self.path.write_text(
            json.dumps(data, indent=2, sort_keys=True) + "\n", encoding="utf-8"
        )

    def acknowledge(self, key: str) -> bool:
        """Clears a trip on `key` and its streaks; false when nothing tripped on that key."""
        if self.tripped is None or self.tripped["key"] != key:
            return False
        self.tripped, self.valid, self.invalid = None, [], []
        self.save()
        return True

    def record(self, label: str, verdict: dict[str, Any]) -> str | None:
        """Counts one run's verdict. Returns the stop message when this run trips the breaker, else None."""
        if verdict.get("valid"):
            self.invalid = []
            fails: dict[str, str] = {}
            for check in verdict.get("checks") or []:
                if not check["ok"]:
                    fails.setdefault(check_key(check), str(check["check"]))
            self.valid = (self.valid + [{"label": label, "fails": fails}])[-TRIP:]
            if len(self.valid) == TRIP:
                keys = sorted({key for run in self.valid for key in run["fails"]})
                for key in keys:
                    if all(key in run["fails"] for run in self.valid):
                        self.tripped = {
                            "kind": "check",
                            "key": key,
                            "example": self.valid[-1]["fails"][key],
                            "labels": [run["label"] for run in self.valid],
                        }
                        break
        else:
            self.valid = []
            reason = reason_key(verdict)
            self.invalid = (self.invalid + [{"label": label, "reason": reason}])[-TRIP:]
            if len(self.invalid) == TRIP and all(
                run["reason"] == reason for run in self.invalid
            ):
                self.tripped = {
                    "kind": "invalid",
                    "key": reason,
                    "example": reason,
                    "labels": [run["label"] for run in self.invalid],
                }
        self.save()
        return stop_message(self.tripped) if self.tripped else None
