---
id: M3.225
title: "Documentation review: manual test every page, make it sharp and consistent"
kind: task
status: done
owner: "doc-writer"
priority: 3
depends_on: [M3.205]
paths: ["docs/**", README.md, "specs/**"]
attempts: 0
max_attempts: 3
escalation: none
created: "2026-12-01T14:36"
updated: "2026-12-01T16:59"
---

# Problem
The owner wants a thorough review and manual test of the documentation: everything must make sense, be sharp and consistent.

# Scope
- Every page under `docs/` and `README.md`, plus the spec sections they cite.
- Manual test, not just the strict build: run each copy-pasteable command and console block against the real CLI (`slipfork --help`, verbs, flags, outputs) on the droplet with a private Btrfs loop mount, never `do_vm.py sync`, never `~/demo`. Check every `forkfile` block parses via `slipfork fmt --check`/`check`.
- Tutorial: each step must work in order from a clean directory. Note every step that doesn't.
- Consistency: one term per concept, same command names and flags everywhere, no stale features from before the M3.22x fixes (ps/status read-only, moved-checkout adoption, `shell <target>`).
- Voice per the dx-first skill: value first, copy-paste snippet in the first 25 lines, <= 2-sentence paragraphs, `!!!` admonitions, no internal ADR/M3.x prose.

# Fix
- Fix every defect found, in place. Keep `docs/forkfile.md` changes that M3.205 needs out of this node until M3.205 is done (it depends on it).
- Report a table: page, defects found, fixed, left open with reason.

# Acceptance
- `make docs-check` green; every command block was actually run or is marked as needing a live world.
- Commit `[M3.225] ...` with explicit paths, done, no push.
