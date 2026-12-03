---
id: M3.237
title: "M3.234 Triad follow-ups: one-off door wire ownership, control-socket helper, one_off_for struct, one-off liveness flag"
kind: task
status: ready
owner: implementer
priority: 3
depends_on: [M3.234]
paths:
  - "crates/slipfork-world/src/control*/**"
  - "crates/slipfork-world/src/control.rs"
  - crates/slipfork/src/world/oneoff.rs
  - crates/slipfork/src/world/runtime/oneoff.rs
  - crates/slipfork/src/world/runtime/pods.rs
  - crates/slipfork/src/daemon/lifecycle/stream.rs
  - crates/slipfork/src/daemon/lifecycle/up/plan.rs
attempts: 0
max_attempts: 3
escalation: none
created: "2026-12-03T11:01"
updated: "2026-12-03T11:01"
---

# Goal
Close the M3.234 arch findings that are design debt, not blockers.

# Findings
- The one-off door wire (`Call`/`Answer`/`call_door` in world/oneoff.rs) lives in the world module; move the wire types and client into the slipfork-world control module beside control.sock (canonical wire owner).
- The control-socket `Request::Stop` sequence is duplicated (world/oneoff.rs and daemon/lifecycle/up/plan.rs); extract one `control::request(pods_dir, &Request)` helper and use it from both.
- `one_off_for` (daemon/lifecycle/stream.rs) takes 5 args; make it a method on a small resolve struct owning reply, project and kinds.
- `launch_pod` calls `mark_live_world()`, so a one-off flips the world-liveness flag that drives empty-world teardown; the one-off path must skip the flag, or the choice must be documented and tested.

# Acceptance
- make check exits 0; the door and the helper have no duplicated protocol code; a unit or lab test proves a one-off does not keep an otherwise empty world alive.
- Live: `tools/do_vm.py test` green after the change (cold store).
- Commit `[M3.237] ...` with explicit paths.
