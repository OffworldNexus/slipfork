---
id: M3.234
title: "exec reaches a crashed service in a one-off pod, and its remedy stops looping back to up"
kind: task
status: done
owner: implementer
priority: 3
depends_on: [M3.233]
paths:
  - "crates/slipfork/src/world/**"
  - "crates/slipfork/src/cli/**"
  - "crates/slipfork/src/daemon/**"
  - "crates/slipfork/src/commands/**"
  - "crates/slipfork/src/ui/report/**"
  - "crates/slipfork/tests/**"
  - Makefile
  - docs/cli.md
attempts: 1
max_attempts: 3
escalation: none
created: "2026-12-03T01:22"
updated: "2026-12-03T11:34"
---

# Owner repro

`web` crashed at start (M3.233). Then:
- `slipfork exec web -- uv sync` / `-- bash` → `error: web is not a running target in this world` +
  `next: run slipfork up or pass a service`. `up` crashes it again, so the remedy loops. A crashed
  service is exactly when you need to get inside it.
- `slipfork exec api -- uv add 'granian[reload]'` (api is an image id) is refused the same way.
- `slipfork exec web` (no `--`) says `exec needs -- before the command` and never mentions
  `slipfork shell web`.
- `exec --help` says TARGET is "Service or image id" but never explains that an image id runs a
  fresh pod.

# Design (conductor decision)

- **`exec <service|image> -- <cmd>` always works while the world is up.** A running service is
  entered as today. A service that is not running (failed, crashed, stopped) or an image id runs a
  **one-off pod** from that service's image, with the service's env, the dev mount, the working
  directory and the world's env subvolume `/opt/slipfork/venv` (M3.233), so the pod sees the same
  packages a service would. It prints one dim line first: `web isn't running; running in a fresh
  pod of image api`.
- **It never changes world state.** It does not start the service, does not touch its `failed`
  record, and the one-off pod is reaped on exit. `ps` still shows `web failed` afterwards.
- **`exec <target>` with no command** points at `slipfork shell <target>` in its `next:` line.
- **World down** (no supervisor) keeps a clear error with `next: slipfork up`, and nothing else
  points back at `up` for a running-world problem.
- Update `docs/cli.md` and the `exec --help` TARGET text (service or image; one-off pod when not
  running).

# Acceptance

- Live on the droplet, with `web` crashed by a bad start: `slipfork exec web -- python -c 'print(1)'`
  prints `1`, exit 0; `slipfork exec web -- false` exits 1; `slipfork ps` still shows `web failed`.
- `slipfork exec web` (no `--`) names `slipfork shell web` in `next:`.
- Lab test for the one-off pod path and for the world-down remedy; `make check`; Triad; commit
  `[M3.234] ...` with explicit paths; done; no push.
