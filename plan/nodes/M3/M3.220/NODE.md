---
id: M3.220
title: "Tutorial: explain the transparent dev mount (inotify/HMR) and UID mapping (no root-owned files)"
kind: task
status: done
owner: "doc-writer"
priority: 3
depends_on: [M3.219]
paths: [docs/tutorial.md]
attempts: 0
max_attempts: 3
escalation: none
created: "2026-11-29T18:41"
updated: "2026-11-29T18:43"
---

# Owner direction

On the sentence "`WORKDIR` is where your checkout appears live, so edits reach the pod without a rebuild; a stage without one refuses a `dev` boot." — expand it to say:

1. **The filesystem is mounted transparently** at that `WORKDIR`, so host file events (inotify) transit into the pod — a dev server, HMR and auto-reload see your edits without a rebuild.
2. **UIDs are mapped**, so anything the pod writes — `uv sync`, codegen, formatters, test snapshots — lands owned by **you** on the host, not root. No `sudo chown`, no root-owned `.venv`/`node_modules`.
3. Keep the fact that a stage without a `WORKDIR` refuses a `dev` boot (brief, no repetition).

# Shape

Two or three short sentences (≤2 per paragraph), in step 1 where `WORKDIR /project` is introduced; terse, no marketing. Do not repeat the same explanation in later steps. Verify the claims: bind mount + inotify propagation; pods run in the single-owner userns so written files map back to the invoking uid.

# Acceptance

- Step 1 explains the transparent mount (file events → HMR) and the UID mapping (no root-owned files from `uv sync`/codegen).
- The `WORKDIR`-required-for-`dev` rule stays but without repeating paragraphs.
- `make docs-check` green; commit `[M3.220] ...` with `docs/tutorial.md` only, done, no push.
