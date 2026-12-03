---
id: M3.238
title: "M3.231 Triad follow-ups: daemon_pid pure-helper test with real processes, do_vm.py and test_do_vm.py under 500 LOC"
kind: task
status: done
owner: implementer
priority: 3
depends_on: [M3.231]
paths:
  - crates/slipfork/tests/critical_fork_live.rs
  - crates/slipfork/tests/critical_status_live.rs
  - crates/slipfork/tests/critical_registry_live.rs
  - crates/slipfork/tests/logs_last_live.rs
  - crates/slipfork/tests/uv_dev_live.rs
  - crates/slipfork/tests/critical_heads_live.rs
  - crates/slipfork/tests/logs_colour_live.rs
  - "crates/slipfork/tests/support/**"
  - tools/do_vm.py
  - "tools/do_vm/**"
  - "tools/tests/**"
  - Makefile
  - crates/slipfork/src/daemon/lifecycle/core.rs
  - "crates/slipfork/src/daemon/lifecycle/core/**"
  - crates/slipfork/tests/critical_daemon.rs
  - crates/slipfork/tests/critical_cli_surface.rs
  - crates/slipfork/tests/critical_host_verbs.rs
  - crates/slipfork/tests/critical_oneoff_live.rs
  - crates/slipfork/tests/ansi_matrix.rs
  - crates/slipfork/tests/daemon_skew_live.rs
  - crates/slipfork/tests/dead_root_btrfs.rs
  - crates/slipfork/tests/dead_root_retire.rs
attempts: 1
max_attempts: 3
escalation: none
created: "2026-12-03T11:42"
updated: "2026-12-03T18:16"
---

# Goal
Close the M3.231 Triad findings that are not blockers.

# Findings
- `daemon_pid()` (crates/slipfork/tests/critical_fork_live.rs) fails closed on exact XDG_RUNTIME_DIR matches, but only a live Btrfs run exercises it. Extract the selection into a pure helper (pids + runtime, environ parsing) and unit-test it with real spawned processes: a lab-exact daemon selected; a leaked `<runtime>-old` or `<runtime>/x` daemon ignored; zero or two exact matches fail closed.
- tools/do_vm.py (~2740 LOC) and tools/tests/test_do_vm.py (~2379 LOC) are both over the 500-LOC limit. Split by surface (sync, test/reap, up/down, status) into tools/do_vm/ modules with the same CLI.
- The harness uses fake CLI binaries (FAKE_CLI_EXIT, FAKE_WORLD_EXIT) in tools/tests/test_do_vm.py; replace the ones that stand in for a real process with real small scripts or drop them. Zero-mock rule for crates; note the harness outcome in the LOG.

- Leaked lab daemons (M3.231 gate runs 4-5): `do_vm.py test` reaped 3 leaked lab daemons at start and still left suite daemons alive at the end. Survivors seen after the suites: critical_registry_live (XDG_RUNTIME_DIR under /var/lib/slipfork/registry-live-*/runtime), logs_last_live (/dev/shm/slipfork-runtime/last-*), uv_dev_live (/dev/shm/slipfork-runtime with XDG_STATE_HOME .../uvdev-*/state). critical_heads_live and logs_colour_live were fixed in M3.231. Each live suite must reap its own daemon on every exit path (StopOnDrop as in support/lab_daemons.rs), and `do_vm.py test` must end with an end-of-run reap that finds 0 (the M3.231 attempt-6 design, saved at /var/tmp/m3231-attempt6.patch when that file exists: TERM then KILL, lab scope only, never the user unit, and a count check that fails the run if any lab daemon survives).

# Acceptance
- make test-tools green; every file touched is under 500 LOC (wc -l proves it).
- critical_fork_live still passes on the droplet through tools/do_vm.py test.
- Commit [M3.238] with explicit paths.
