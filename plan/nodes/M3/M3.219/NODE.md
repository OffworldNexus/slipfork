---
id: M3.219
title: "Tutorial: use @uv/@pnpm prequels in steps 1/3 and explain the sugar; step 5 refines for prod"
kind: task
status: done
owner: "doc-writer"
priority: 3
depends_on: []
paths: [docs/tutorial.md]
attempts: 1
max_attempts: 3
escalation: none
created: "2026-11-29T18:41"
updated: "2026-11-29T18:42"
---

# Owner direction

On `run: uv run uvicorn app:api --host 0.0.0.0 --port $port`: "Isn't it missing the @? would definitely be nice to explain what it does to use that syntactic sugar at this point."

So use the prequel in the early steps and explain it there — it is not the dev feature, it is dependency sync.

# Facts (verified in `crates/slipfork-forkfile/src/boot.rs`)

- `@uv` = a deduplicated `uv sync` node per `(image, lockfile root)`, then the command runs the installed binary directly (`.venv/bin/<bin>`); `@pnpm` = `pnpm install` + `node_modules/.bin/<bin>`.
- It is optional sugar: `uv run` would sync implicitly, but the prequel makes the install an explicit, cached, visible step and avoids re-syncing inside every start.
- `specs/01` notes the prequel belongs inside `on dev` **because it installs dev dependencies** — that refinement belongs to step 5, when production appears.

# Changes in `docs/tutorial.md`

1. **Step 1** uses `run: @uv run uvicorn app:api --host 0.0.0.0 --port $port` and its "What this says" list gains a bullet explaining the sugar: `@uv` asks Slipfork to run the lockfile's `uv sync` once for this image before starting, then launch the installed binary — so dependencies install in their own cached step instead of on every start.
2. **Step 3** uses `run: @pnpm exec vite dev --host 0.0.0.0 --port $port` with the same one-line explanation (`pnpm install` prequel, then `node_modules/.bin/vite`).
3. **Step 5**, where `on dev`/stages/features appear, adds one sentence: once there is a production stage, the prequel belongs inside `on dev`, because it installs dev dependencies; production installs from the lockfile at build time (`--no-sync` in the `CMD`).

Keep the grep gate: `on dev`, `--reload`, `stage`, `features` still appear only in step 5; `@uv`/`@pnpm` now appear in steps 1/3 with their explanation and again in step 5's refinement. `make docs-check` green.

# Acceptance

- Steps 1 and 3 use the prequel and explain what `@` does in the same step; step 5 explains the dev/prod refinement.
- No claim contradicts `specs/01` or `boot.rs`; commit `[M3.219] ...` with `docs/tutorial.md` only, done, no push.
