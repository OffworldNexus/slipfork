---
id: M3.210
title: "Wire the forkfile highlight check into make docs-check (script lives outside docs_dir)"
kind: task
status: done
owner: implementer
priority: 3
depends_on: []
paths: [Makefile, "docs/javascripts/**"]
attempts: 1
max_attempts: 3
escalation: none
created: "2026-11-29T15:19"
updated: "2026-11-29T15:21"
---

# Problem

`M3.208` fixed the Forkfile fence highlighting and added a real check (`docs/javascripts/forkfile-highlight.check.mjs`) that asserts the built HTML gets coloured tokens, the CSS link is shipped byte-identically, and the keyword set has no drift. It is **not** wired into `make docs-check`, so the fix can silently rot; and the check currently lives under `docs_dir`, where the site build would publish it unless excluded.

# Fix

- Move the check outside `docs/` (e.g. `tools/check_forkfile_highlight.mjs`) or keep it under `docs/javascripts/` and add it to `zensical.toml` `exclude_docs`; either way it must not appear in the published site.
- Run it from `make docs-check` after `zensical build --strict` (node or bun, whichever the repo already uses), failing the target with a one-line reason.
- Keep the check dependency-free and fast.

# Acceptance

- `make docs-check` fails if forkfile tokens are not coloured in the built page (verify by planting a regression, then reverting).
- The published site contains no check script; `guard.py`/`make check` green; commit `[M3.210] ...`, done, no push.
