---
id: M3.247
title: "Docs tutorial: Django-style parts, live-run captures, notes project"
kind: task
status: done
owner: "doc-writer"
priority: 3
depends_on: []
paths: ["docs/tutorial/**", docs/tutorial.md, docs/cli.md, docs/forkfile.md, docs/install.md]
attempts: 0
max_attempts: 3
escalation: none
created: "2026-12-03T21:28"
updated: "2026-12-04T10:14"
---

# Owner direction (tutorial, `docs/tutorial.md`), page 2 of the page-by-page docs pass

## Voice: active, with purpose
The opening ("Slipfork runs a Python API, a SvelteKit front end and PostgreSQL as one local world, then forks that world… You build it from one Forkfile in five steps.") is boring and passive. The tutorial is active: **we** are building something, for a reason. Open in that shape, for example: "We develop a two-tier app: SvelteKit for the front end, FastAPI for the back end, PostgreSQL behind it, and then we fork the whole thing so two changes run side by side." Every section says what we're doing next and why.

## Rules
- **No made-up command boxes or outputs.** Every code block is either a file we write or a command we run, and every output shown is the real one captured on the droplet. Delete any illustrative or invented terminal box.
- **No commands in inline backticks** in prose. A command the reader runs goes in a code block, introduced by a sentence that says why. Example of the expected shape: "You can already serve it from your machine:" + code block (`uv run uvicorn …`) + "That runs only on your laptop. We want it inside the Slipfork world, next to its database, so we give it a Dockerfile." Kill riddle sentences like "`uv run uvicorn app:api` serves it on 127.0.0.1:8000; stop it once / answers."
- **No "What this says" walls.** Explanations of a file go **inline as comments in the file** (Dockerfile `#`, Forkfile `#`, Python `#`), right where the line is. Prose around a block is one or two sentences of intent at most.
- **"Why a Dockerfile" is the wrong idea.** Reframe it as: we build on the Dockerfile you already know, but Slipfork runs its own thing, its native engine, no Docker daemon. Say it sharply, as an action, and make the text below it sharper in the same idea.
- **The Btrfs callout stays.**
- Every section must feel actionable: a step the reader does, the file or command, the real result, then on to the next.
- The back end is **FastAPI** (served by uvicorn under `@uv`), the front end SvelteKit with `@pnpm`, plus PostgreSQL; keep the five-step arc (one service, then the database, then the front, then features/dev vs prod, then fork). It must stay consistent with what shipped in M3.233 (world-owned venv, image Python satisfies `requires-python`, plain `uv run` is safe), M3.234 (`exec` into a crashed service), M3.239 (pods' own `node_modules`; pnpm build-script approval in `pnpm-workspace.yaml` for esbuild), M3.243 (long fork names work) and M3.228 (`up -F` persists).
- Same voice rules as the home page (M3.245): one sharp idea per paragraph, ≤2 sentences, no romanticized examples, no internal M3.x prose.

# Acceptance
- The whole tutorial was run end to end on the droplet from a clean directory, exactly as written (`tools/do_vm.py`, private store, no reset of other leads' stores, droplet runs serialized with other leads); every pasted output is the captured one.
- Grep proof: no inline-backticked command in prose that the reader is meant to run; no "What this says" headings; no code block without a real origin (file we write, command we run, captured output).
- `make docs-check` green; Triad once (review-ux weighted), one fix pass; commit `[M3.247] ...` with explicit paths; done; no push.
- Reply with the new section headings and their first sentences for the owner's review.
