---
id: M3.214
title: "Tutorial: no dev feature before step 5 (plain run:, no on dev/@uv/--reload in steps 1-4)"
kind: task
status: done
owner: "doc-writer"
priority: 3
depends_on: []
paths: [docs/tutorial.md]
attempts: 1
max_attempts: 3
escalation: none
created: "2026-11-29T18:23"
updated: "2026-11-29T18:29"
---

# Owner direction

On step 1's Forkfile: "At this point we're not having a prod version so there's no point introducing the concept of dev feature... you'll do that later."

So **steps 1–4 must not use `on dev` at all**. The feature conditional, the `@uv`/`@pnpm` boot-sync prequels, `--reload` and the stage split are introduced in **step 5** ("one base, dev and prod"), not before.

# Changes

1. **Step 1 service** becomes a plain `run:` (no `on dev` block, no `@uv`, no `--reload`):
   ```forkfile
   image hello . {
     service web {
       port 8000
       route /

       run: uv run uvicorn app:api --host 0.0.0.0 --port $port
     }
   }
   ```
   `uv run` syncs the project environment on first run inside the mounted checkout, so the example still works without the prequel; the "What this says" list drops the `on dev` bullet and says plainly that `run:` is the service's boot command.
2. **Step 3 front** likewise drops `on dev` — install then run:
   ```forkfile
   image frontend ./front {
     service front {
       port 5173
       route /

       run: pnpm install --frozen-lockfile && pnpm exec vite dev --host 0.0.0.0 --port $port
     }
   }
   ```
   (Verify the command shape is plausible for a SvelteKit app scaffolded with pnpm; adjust to `pnpm dev --host …` if cleaner, but no `@pnpm` prequel here.)
3. **Step 5 must now teach, explicitly:** the `dev` feature, `on dev { … }`, the `@uv`/`@pnpm` boot-sync prequel, `--reload`, the `dev`/`prod` stages and `-F -dev`. It is the first place these appear; say why they exist (dev = live mount + HMR; prod = built artifact), and why the prequel belongs inside `on dev`.

# Keep

Everything else: file paths per snippet, "What this says" per step, stage-free steps 1–4, the owner's intro, the Dockerfile rationale paragraph, ≤80-char code, `make docs-check` green.

# Acceptance

- `rg -n "on dev|@uv|@pnpm|--reload|stage dev" docs/tutorial.md` hits only step 5 (and only where step 5 explains them).
- Steps 1–4 work as written without the dev feature existing in the reader's mind; `make docs-check` green.
- Commit `[M3.214] ...` with `docs/tutorial.md` only, done, no push.
