---
id: M3.242
title: "Test-suite hygiene: split the >500-LOC critical live files and make every live suite reap its own daemon with an end-of-test assert"
kind: task
status: ready
owner: implementer
priority: 3
depends_on: [M3.238]
paths:
  - crates/slipfork/tests/critical_fork_live.rs
  - crates/slipfork/tests/critical_status_live.rs
  - crates/slipfork/tests/critical_registry_live.rs
  - crates/slipfork/tests/critical_daemon.rs
  - crates/slipfork/tests/critical_cli_surface.rs
  - crates/slipfork/tests/critical_host_verbs.rs
  - crates/slipfork/tests/daemon_skew_live.rs
  - crates/slipfork/tests/critical_world_journey.rs
  - crates/slipfork/tests/critical_oneoff_live.rs
  - "crates/slipfork/tests/support/**"
attempts: 0
max_attempts: 3
escalation: none
created: "2026-12-03T17:30"
updated: "2026-12-03T17:30"
---

# Goal
M3.238 left three pre-existing >500-LOC critical live files and four suites that still SIGKILL or skip the end-of-test daemon assert.

# Work
- Split critical_fork_live.rs (~2600), critical_status_live.rs (~3150), critical_registry_live.rs (~825) by surface into files under 500 LOC each (same test names and assertions; move, do not weaken). critical_* files are protected: the split keeps every test name and is authorized by this node.
- Audit and fix: critical_daemon, critical_cli_surface, critical_host_verbs, daemon_skew_live reap with SIGKILL or no end-of-test assert; make each use the shared lab daemon teardown (TERM then KILL survivors) and assert none left; critical_status_live and critical_world_journey get the test-end assert; critical_oneoff_live verified.

# Acceptance
- wc -l < 500 on every file in the split; the test names before and after match (list in LOG).
- Every live suite asserts its own daemon is gone at test end (list in LOG).
- make check green; do_vm.py test green with the unit active after the run and zero leftover lab daemons; commit [M3.242] with explicit paths.
