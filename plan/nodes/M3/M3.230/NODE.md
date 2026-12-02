---
id: M3.230
title: "Live journey asserts the pre-M3.227 down behaviour (PR #9 CI red)"
kind: task
status: done
owner: implementer
priority: 3
depends_on: []
paths: [crates/slipfork/tests/critical_status_live.rs, "crates/slipfork/tests/**", tools/do_vm.py, Makefile]
attempts: 0
max_attempts: 3
escalation: none
created: "2026-12-02T21:57"
updated: "2026-12-02T23:59"
---

# Problem

PR #9 CI `live` failed in `crates/slipfork/tests/critical_status_live.rs:2631` (`live_moved_checkout_is_adopted_once_and_ps_never_lies`): it asserts `down` on a checkout-missing root clears the row's problem. M3.227 (`84eacd6`) settled the design: `down` never destroys data; on a root whose checkout is gone but whose store is alive it stops the world and keeps the row with a remedy naming `slipfork drop <world>`; `drop` deletes it. `make check` does not run live suites, so this was missed.

# Fix

Update the journey to the shipped design: after `down`, exactly one `stopped` row whose `problem` names `drop`; then `drop <world>` succeeds and the row is gone from `status --json`, with no `worlds/<world>` subvolume left. Do not weaken the moved-checkout adoption and pid-stability assertions. Then run every live suite (`make live-test` / `tools/do_vm.py test`) on HEAD and fix any other live assertion that encodes the pre-M3.227 `down` behaviour the same way.

# Acceptance

- `tools/do_vm.py test` exit 0 on HEAD, including `critical_status_live` and `dead_root_btrfs`.
- `critical_guard` OK for this node; commit `[M3.230] ...` with explicit paths; done; no push.
