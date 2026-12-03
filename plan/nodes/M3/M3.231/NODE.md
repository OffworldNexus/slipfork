---
id: M3.231
title: "Live harness: target the lab's own daemon and reap leaked lab daemons"
kind: task
status: done
owner: implementer
priority: 3
depends_on: []
paths:
  - crates/slipfork/tests/critical_fork_live.rs
  - crates/slipfork/tests/critical_heads_live.rs
  - crates/slipfork/tests/logs_colour_live.rs
  - tools/do_vm.py
  - tools/tests/test_do_vm.py
  - tools/tests/test_live_suites.py
  - Makefile
attempts: 1
max_attempts: 5
escalation: none
created: "2026-12-03T00:05"
updated: "2026-12-03T13:35"
---

# Problem

On the droplet, `critical_fork_live::failed_fork_publish_rolls_back_without_leaking` failed because lab daemons leaked by earlier failed runs were still alive. `daemon_pid()` (`crates/slipfork/tests/critical_fork_live.rs:448`) takes the first `__daemon` whose environ merely *contains* the lab scope, so the test blocked the wrong daemon's lease publish and the real one succeeded. `tools/do_vm.py` `suite_command` (~2260) never reaps leftover lab daemons, unlike the Makefile `live-test` loop. CI is green on this test; this is a harness false-red.

# Fix

- `daemon_pid()` selects the daemon whose `XDG_RUNTIME_DIR` (or state home) EQUALS the lab's own value, not one that contains it; exactly one match or fail closed naming the candidates.
- `tools/do_vm.py` reaps leftover lab-scoped `slipfork __daemon` processes before `test`, with the same scope rules as the Makefile `live-test` loop; never touches the system user unit's daemon.

# Acceptance

- With a deliberately leaked lab daemon present, the test still targets its own daemon and passes.
- `tools/tests` green; `tools/do_vm.py test` exit 0; `critical_guard` OK; commit `[M3.231] ...`; done; no push.
- `do_vm.py sync` must leave `systemctl --user is-active slipfork` active for the suite user, verified after sync; otherwise `up` runs ephemeral ("daemon not installed"). Observed at 66767c2: sync reported success but the unit was `inactive`. If it also reproduces with a clean package install (not `do_vm.py`), it is a product bug and moves to M3.235.
- `tools/do_vm.py test` derives its suite list from the Makefile `LIVE_SUITES` (one source of truth, parsed or echoed by a `make print-live-suites` target), not a hardcoded list. A `tools/tests` check fails when a live-gated test target (any `crates/*/tests/*.rs` that requires the `live` feature, or whose name matches `*_live.rs`) is missing from `LIVE_SUITES`. An explicit opt-out list lives in the same file and is used only with a written reason.
- Every `make live-test` / `do_vm.py test` run reaps leaked lab daemons under the suite runtime AND under `SLIPFORK_TEST_ROOT` (the registry-live daemons left outside `/dev/shm/sf-live-runtime` by an earlier run were not reaped).
- `do_vm.py sync` must not build against stale artifacts: the droplet product build failed with E0432/E0425 after a sync because the old `target/` kept fingerprints for `slipfork-forkfile` and `slipfork-world`. Sync clears the workspace crates' artifacts (or resets mtimes) before building; the acceptance is a sync over a changed tree that builds without `cargo clean`.
