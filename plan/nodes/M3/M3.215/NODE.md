---
id: M3.215
title: "Tutorial step 5: title/intro state the dev-vs-prod reconciliation goal (multi-stage + feature switches)"
kind: task
status: superseded
owner: "doc-writer"
priority: 3
depends_on: []
paths: [docs/tutorial.md]
attempts: 0
max_attempts: 3
escalation: none
created: "2026-11-29T18:27"
updated: "2026-11-29T18:27"
---

# Owner direction

Step 5 is titled "One base, a dev and a prod stage" and opens with mechanism. The owner wants the **goal** in the title and the intro paragraph: transform the Dockerfiles so the same project works for **development** (dev servers, HMR, auto-reload) and **production** (compiled artifacts, no reload) — the question being "how do we reconcile those two things easily?" The answer is **multi-stage Dockerfiles + feature-based config switches**.

# Change

- Retitle step 5 so it names the goal, e.g. `## 5. One Dockerfile for development and production`.
- Replace its opening paragraph with the goal framing, in this order:
  1. development wants a dev server, HMR and auto-reload;
  2. production wants compiled assets and no reload;
  3. keeping two Dockerfiles drifts apart;
  4. so the goal is to reconcile both in one Dockerfile — done with multi-stage builds and feature-based switches (`dev` on/off).
- Then the existing mechanism content (base → dev/prod stages, `on dev: stage dev`, `-F -dev`, `arg`) follows, with its wording adjusted so it reads as the answer rather than a new topic.
- Keep the "why the `@uv`/`@pnpm` prequel lives inside `on dev`" note and the `-F -dev` behaviour accurate.

# Acceptance

- The step's title and first paragraph state the dev-vs-prod reconciliation goal; multi-stage + feature switches named as the answer.
- No duplicated goal text elsewhere; ≤2-sentence paragraphs; `make docs-check` green.
- Commit `[M3.215] ...` with `docs/tutorial.md` only, done, no push.
