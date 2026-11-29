---
id: M3.209
title: "Docs: remove the Support section (wrong-conversation paste)"
kind: task
status: done
owner: "doc-writer"
priority: 3
depends_on: []
paths: [docs/index.md, README.md]
attempts: 1
max_attempts: 3
escalation: none
created: "2026-11-29T15:14"
updated: "2026-11-29T15:15"
---

# Problem

The Support section was pasted from the wrong conversation. Owner: "Just remove this, that was me pasting wrong prompt in wrong place."

# Change

- Delete the `## Support` section from `docs/index.md`.
- Restore `README.md:13` to the sentence it had before the support line was appended (keep the pre-1.0 note itself).
- Grep `docs/` and `README.md` for "support plan" / "absolute emergency" and leave no trace.

# Acceptance

- No support section, no leftover wording; `make docs-check` green; commit `[M3.207] ...` with those two files, done, no push.
