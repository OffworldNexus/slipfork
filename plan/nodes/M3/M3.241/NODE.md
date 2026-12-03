---
id: M3.241
title: "One-off pods never keep an empty world alive: live proof of start_pod wiring and empty-world teardown"
kind: task
status: ready
owner: implementer
priority: 3
depends_on: [M3.237]
paths:
  - crates/slipfork/tests/critical_oneoff_live.rs
  - crates/slipfork/tests/oneoff_empty_world_live.rs
  - crates/slipfork/src/world/runtime/pods.rs
  - crates/slipfork/src/world/runtime/oneoff.rs
  - Makefile
attempts: 0
max_attempts: 3
escalation: none
created: "2026-12-03T16:53"
updated: "2026-12-03T16:53"
---

# Goal
M3.237 proved the one-off liveness DECISION with a unit table; the wiring (start_pod calls mark_live_world only for World pods) and the empty-world teardown are not covered by any lab test.

# Acceptance
- A live test on the droplet: a world whose only pod is a one-off exec (no services up) is torn down by the empty-world rule after its idle window; a world with a live service is never torn down by a one-off exec.
- The test is real (real daemon, real Btrfs, real pods), in a new unprotected file registered in LIVE_SUITES (the drift check enforces it).
- make check green; tools/do_vm.py test green with the unit active after the run; commit [M3.241] with explicit paths.
