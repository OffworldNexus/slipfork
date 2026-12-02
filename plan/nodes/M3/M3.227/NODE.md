---
id: M3.227
title: "Stale root world row: up adopts it into a dead store and no verb removes it"
kind: task
status: done
owner: implementer
priority: 3
depends_on: []
paths:
  - "crates/slipfork/src/daemon/**"
  - "crates/slipfork/src/cli/**"
  - "crates/slipfork/src/status/**"
  - "crates/slipfork-world/src/ledger/**"
  - "crates/slipfork/tests/**"
  - "crates/slipfork-world/tests/**"
  - docs/cli.md
  - docs/troubleshooting.md
  - "specs/02-cli-ux.md"
attempts: 0
max_attempts: 3
escalation: none
created: "2026-12-02T20:59"
updated: "2026-12-02T21:56"
---

# Defects (found by M3.226 live tutorial run)
1. A ledger row named hello whose checkout and store_root were both deleted (old /var/tmp loop mount). A new hello checkout runs slipfork up: it prints 'adopted world hello: <old> -> <new>' then fails 'cannot prepare the image store: <old>/.slipfork-store is not on Btrfs'. Every later up fails the same way: the project name is bricked.
2. No verb removes that row. 'slipfork down hello' prints '✓ Stopped hello' and the row stays; 'slipfork drop hello' says root worlds can't be dropped.

# Fix
- Adoption (M3.212) must only adopt when the row's store_root is still a usable store. If the store is gone, the world's data is gone: do not adopt, retire the dead row, and boot fresh in the new checkout's store, printing one informational line.
- A root world whose checkout is gone must be removable: 'down' on a broken root world with a missing checkout removes its row (and any leftover subvolumes in a still-reachable store). Check specs/02 for the intended verb; if the spec is silent, choose down and update specs/02 + docs/cli.md in the same change.
- ps/status stay read-only (M3.223).

# Acceptance
- Lab test: create row, delete checkout + store, new checkout same name: up boots fresh, no adoption into the dead store. down on a broken root removes it from ps.
- Live on droplet. make check; Triad; commit [M3.227], done, no push.
