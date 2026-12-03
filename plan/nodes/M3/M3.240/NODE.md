---
id: M3.240
title: "uv install stamp must hash pyproject.toml, not only uv.lock (stale venv after a pyproject-only edit)"
kind: task
status: superseded
owner: implementer
priority: 3
depends_on: [M3.236]
paths:
  - "crates/slipfork-forkfile/src/boot/**"
  - "crates/slipfork/src/world/runtime/**"
  - crates/slipfork/src/world/supervise.rs
  - crates/slipfork/tests/critical_forkfile.rs
  - crates/slipfork/tests/critical_world_journey.rs
attempts: 0
max_attempts: 3
escalation: none
created: "2026-12-03T14:54"
updated: "2026-12-03T16:23"
---

# Problem
M3.236 gave the lease head a pyproject.toml test: a pyproject-only edit moves the head. But the uv install stamp still hashes uv.lock only, so a pyproject-only change can leave the venv stale and not rebuild.

# Fix
The uv install stamp hashes pyproject.toml together with uv.lock (the same inputs the head uses). A stale stamp over a changed pyproject rebuilds the venv.

# Acceptance
- A unit test fails before and passes after: a stamp recorded for one pyproject does not match after its pyproject changes.
- Live: a pyproject-only edit in the lab forces a rebuild (the venv inode or the stamp changes).
- make check green; do_vm.py test green; commit [M3.240] with explicit paths.
