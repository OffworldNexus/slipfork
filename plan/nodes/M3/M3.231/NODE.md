---
id: M3.231
title: "Live harness: target the lab's own daemon and reap leaked lab daemons"
kind: task
status: active
owner: implementer
priority: 3
depends_on: []
paths: [crates/slipfork/tests/critical_fork_live.rs, tools/do_vm.py, tools/tests/test_do_vm.py]
attempts: 0
max_attempts: 3
escalation: none
created: "2026-12-03T00:05"
updated: "2026-12-03T00:05"
---

# Problem

On the droplet, `critical_fork_live::failed_fork_publish_rolls_back_without_leaking` failed because lab daemons leaked by earlier failed runs were still alive. `daemon_pid()` (`crates/slipfork/tests/critical_fork_live.rs:448`) takes the first `__daemon` whose environ merely *contains* the lab scope, so the test blocked the wrong daemon's lease publish and the real one succeeded. `tools/do_vm.py` `suite_command` (~2260) never reaps leftover lab daemons, unlike the Makefile `live-test` loop. CI is green on this test; this is a harness false-red.

# Fix

- `daemon_pid()` selects the daemon whose `XDG_RUNTIME_DIR` (or state home) EQUALS the lab's own value, not one that contains it; exactly one match or fail closed naming the candidates.
- `tools/do_vm.py` reaps leftover lab-scoped `slipfork __daemon` processes before `test`, with the same scope rules as the Makefile `live-test` loop; never touches the system user unit's daemon.

# Acceptance

- With a deliberately leaked lab daemon present, the test still targets its own daemon and passes.
- `tools/tests` green; `tools/do_vm.py test` exit 0; `critical_guard` OK; commit `[M3.231] ...`; done; no push.
