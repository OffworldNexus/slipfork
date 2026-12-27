#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Hold the lab VM gate once for a batch of VM work (trial #361, owner answer #383, A2).

    uv run --no-project tools/trial/vm_batch.py --label a3 -- bash steps.sh

Takes /var/tmp/slipfork-vm-gate.lock (blocking, as tools/do_vm.py does) and records the batch in
TRIAL_ROOT/gate-batch.json, so the wrapper's calls inside the batch skip the lock instead of queueing
behind it. Every hold's length goes to TRIAL_ROOT/holds.log. A model run is not a batch: a batch
holding the gate while a model thinks would hold it idle, so model runs take the gate per VM call.
"""

from __future__ import annotations

import fcntl
import json
import os
import subprocess
import sys
import time
from pathlib import Path

TRIAL_ROOT = Path("/var/tmp/slipfork-sandbox-trial")
GATE_LOCK = Path("/var/tmp/slipfork-vm-gate.lock")
BATCH_FILE = TRIAL_ROOT / "gate-batch.json"
HOLDS_LOG = TRIAL_ROOT / "holds.log"


def main(argv: list[str]) -> int:
    if "--" not in argv or "--label" not in argv[: argv.index("--")]:
        print("usage: vm_batch.py --label <name> -- <command...>", file=sys.stderr)
        return 2
    split = argv.index("--")
    label = argv[argv.index("--label") + 1]
    command = argv[split + 1 :]
    if not command:
        print("usage: vm_batch.py --label <name> -- <command...>", file=sys.stderr)
        return 2
    TRIAL_ROOT.mkdir(parents=True, exist_ok=True)
    fd = os.open(GATE_LOCK, os.O_RDWR | os.O_CREAT, 0o644)
    waiting_since = time.monotonic()
    fcntl.flock(fd, fcntl.LOCK_EX)
    waited = time.monotonic() - waiting_since
    started = time.time()
    rc = 1
    BATCH_FILE.write_text(
        json.dumps({"pid": os.getpid(), "label": label, "started": int(started)}) + "\n"
    )
    try:
        rc = subprocess.run(command, check=False).returncode
    finally:
        held = time.time() - started
        BATCH_FILE.unlink(missing_ok=True)
        with HOLDS_LOG.open("a", encoding="utf-8") as log:
            log.write(
                f"{int(started)} held={held:.1f}s label={label} waited={waited:.1f}s rc={rc}\n"
            )
        fcntl.flock(fd, fcntl.LOCK_UN)
        os.close(fd)
    return rc


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
