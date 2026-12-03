---
id: M3.243
title: "Socket paths are length-independent: a long fork or project name must not make fork refuse on AF_UNIX 108 bytes"
kind: task
status: ready
owner: implementer
priority: 3
depends_on: [M3.239]
paths:
  - "crates/slipfork-world/src/control/**"
  - "crates/slipfork-world/src/runtime_dir.rs"
  - "crates/slipfork-world/src/ledger/**"
  - "crates/slipfork/src/world/**"
  - "crates/slipfork/src/daemon/**"
  - "crates/slipfork/tests/**"
  - Makefile
attempts: 0
max_attempts: 3
escalation: none
created: "2026-12-03T20:06"
updated: "2026-12-03T20:06"
---

# Problem
A control socket is `<runtime>/slipfork/pods/<world>/control.sock` and `unix_path` refuses any path of 100 bytes or more (control/mod.rs). A fork world is `<fork>--<project>`, and names have no length cap. With the default runtime `/run/user/1000` (14 bytes), a fork plus project of 56 bytes or more is refused: a 40-character branch with an 18-character project fails `slipfork fork`. The product refuses (no corruption), but the user cannot fork a long branch name.

# Fix
Make every socket path length-independent: a short fixed directory plus a short digest of the world (or pod) id, e.g. `<runtime>/slipfork/s/<hash>.sock`, with the mapping from world id to socket recorded in the world ledger, so `ps`/`logs`/`exec`/`down` find it by id, never by constructing the long path. The long-name path must not reach AF_UNIX at all.

# Acceptance
- Unit: the socket path length is bounded for any valid world name (the digest, not the name).
- Live (new unprotected file, registered in LIVE_SUITES): a project named with 18 characters and a branch with 40 characters forks, `up`s, and `ps`/`down` work by name.
- make check green; do_vm.py test green with the unit active after the run; commit [M3.243] with explicit paths.
