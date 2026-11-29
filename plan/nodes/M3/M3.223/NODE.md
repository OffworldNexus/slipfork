---
id: M3.223
title: ps kills the running world (converge runs on inspection and reaps a live supervisor)
kind: task
status: done
owner: implementer
priority: 3
depends_on: []
paths:
  - crates/slipfork/src/daemon/ps.rs
  - "crates/slipfork/src/daemon/ps/**"
  - "crates/slipfork/src/daemon/reconcile/**"
  - "crates/slipfork/src/status/**"
  - "crates/slipfork/src/daemon/lifecycle/**"
  - "crates/slipfork/src/cli/**"
  - crates/slipfork/src/daemon/converge.rs
  - crates/slipfork/src/daemon/serving.rs
  - crates/slipfork/src/daemon/rpc.rs
  - crates/slipfork/src/world/mod.rs
  - "crates/slipfork-world/src/ledger/converge/**"
  - "crates/slipfork-world/src/engine/observe.rs"
  - "crates/slipfork-world/tests/ledger_converge_lab.rs"
  - "crates/slipfork-world/tests/fork_flat_live.rs"
  - crates/slipfork/tests/critical_status_live.rs
  - crates/slipfork/tests/critical_daemon.rs
  - "crates/slipfork/tests/support/**"
  - "specs/03-under-the-hood.md"
attempts: 1
max_attempts: 3
escalation: none
created: "2026-11-29T20:54"
updated: "2026-11-29T21:31"
---

# Bug (critical): a read-only `ps` kills the running world

```
$ slipfork up
✓ [2/2] start  docs  ready  … 673ms
✓ Ready -> http://slipfork.localhost      # serving

$ slipfork ps
○ slipfork  ~/slproj/slipfork  stopped    # and the server is DEAD
```

`ps` (and probably `status`) is executing something that mutates: the convergence path runs before `ps` (M3.140: ConvergeExecutor on start and before `up`/`ps`), and with a stale row state (`stopped`) it reaps the world — killing the supervisor/pods. A read-only inspection must never stop a world, and must never be able to.

# Fix

- **`ps`/`status` must not run `ConvergeExecutor`.** They may *observe* and report divergence (broken/missing), but never apply an action that stops processes, destroys subvolumes or deletes rows. If convergence is needed, say `next: slipfork up` and do it there.
- Converge (wherever it does run) must be **liveness-authoritative**: a world whose supervisor answers (pid + control socket) is live, and no action may reap it regardless of a stale ledger state.
- Re-check the M3.212 adoption/collapse path for the same class: collapsing duplicate rows or adopting must never tear down a live supervisor.
- Regression test: start a world, record the supervisor pid + control socket, run `ps` and `status` (plain and `--json`), then assert the pid is unchanged, the socket still answers and both commands report `running`/`live`.

# Acceptance

- Live repro: `up` → `ps` → the world keeps serving (curl 200), `ps` says running; same for `status`.
- Killing a world stays the job of `down`/`drop` only.
- `make check`; Triad (arch/tests/ux); commit `[M3.223] ...` on `release/0.2.0`, done, no push.
