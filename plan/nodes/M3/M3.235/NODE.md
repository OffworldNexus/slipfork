---
id: M3.235
title: "Upgrade: a newer CLI should hand over from an older running daemon instead of asking for a manual kill"
kind: task
status: ready
owner: implementer
priority: 3
depends_on: [M3.233]
paths:
  - "crates/slipfork/src/daemon/**"
  - "crates/slipfork/src/cli/**"
  - "crates/slipfork/tests/**"
  - "packaging/**"
  - docs/install.md
  - docs/troubleshooting.md
attempts: 0
max_attempts: 3
escalation: none
created: "2026-12-03T02:34"
updated: "2026-12-03T02:34"
---

# Problem

After upgrading the binary (`make install`, or a package upgrade) while an older per-user daemon is running, `slipfork up` detects the stale daemon and refuses with a clear error, but the remedy is to kill the old daemon by hand. Every developer upgrade hits this. Seen live during M3.233 on the droplet.

# Fix

A newer CLI that finds an older daemon hands over automatically: it asks the old daemon to shut down gracefully (worlds keep serving through the existing survivor adoption, M3.223), starts the new daemon (through the systemd user unit when it owns the daemon, `systemctl --user restart slipfork`), and prints one dim line (`upgraded daemon 0.2.0-rc → 0.2.0`). If handover can't be done safely (e.g. a world mid-boot), refuse with one line + `next:` naming the exact command. Check what the package postinst already does, so the two paths agree.

# Acceptance

- Live: running daemon from build A, install build B, `slipfork up` succeeds with the one handover line; serving worlds keep the same pid and answer 200 throughout.
- Lab test; `make check`; commit `[M3.235] ...`; done; no push.
