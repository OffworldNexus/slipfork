---
id: M3.228
title: "Tutorial: up -F persists to features.json (spec 02:251), fix the claim"
kind: task
status: done
owner: "doc-writer"
priority: 3
depends_on: []
paths: [docs/tutorial.md]
attempts: 0
max_attempts: 3
escalation: none
created: "2026-12-02T20:59"
updated: "2026-12-02T21:00"
---

# Problem

`docs/tutorial.md:446` says `-F` leaves `.slipfork/features.json` untouched. `specs/02-cli-ux.md:251` and `docs/cli.md:94` say `up` and `fork` persist `-F`; only `env` evaluates without writing. The CLI persists, as the spec says.

# Fix

Show that `up -F -dev` persists like `features -dev`, keep `features reset` as the way back, and mention `slipfork env -F -dev` as the no-write evaluation only if it fits the flow.

# Acceptance

- The tutorial matches spec 02:251 and `docs/cli.md`.
- `make docs-check` green; commit `[M3.228] ...` with `docs/tutorial.md` and the node files only; done; no push.
