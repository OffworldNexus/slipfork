---
id: M3.207
title: "Tutorial: project first, then Dockerfile/Forkfile; owner intro; explicit file paths; uv not pip"
kind: task
status: done
owner: "doc-writer"
priority: 3
depends_on: []
paths: [docs/tutorial.md]
attempts: 1
max_attempts: 3
escalation: none
created: "2026-11-29T15:14"
updated: "2026-11-29T15:16"
---

# Problem

Owner review of `docs/tutorial.md`:

1. **Wrong order.** Step 1 shows the `Forkfile` and then says to create the project ("you can't show the forkfile and then create the folder for the project"). It must start by initializing the project and writing the Python code, then add the Forkfile that serves it.
2. **Dry intro.** Replace "Four steps add a Python API, …" with the owner's framing:
   > We want to create a realistic project: a SvelteKit front-end, backed by a Python API which itself relies on a PostgreSQL database. The tutorial shows how to set up a development environment with Slipfork, then how to fork it so different aspects can be worked on in parallel.
3. **No file names or locations.** "This is super dry, you're not even saying where to create the files or how to name them." Every file gets an explicit path relative to the project root and a sentence saying where to put it.
4. The tutorial's Dockerfile still installs uv with `pip`; use the project's uv image pattern instead.

# Rewrite shape

For each step: **do first, configure second**.

1. **The Python API** — `uv init hello`, `cd hello`, `uv add fastapi uvicorn`; create `app.py` (say: "in `hello/app.py`"); run it once locally if useful; **then** add `Dockerfile` ("save as `hello/Dockerfile`") and `Forkfile` ("save as `hello/Forkfile`"); `slipfork up`.
   - Dockerfile uses uv, not pip:
     ```dockerfile
     FROM python:3.13-slim AS dev
     COPY --from=ghcr.io/astral-sh/uv:latest /uv /uvx /bin/
     ARG port
     WORKDIR /project
     ```
2. PostgreSQL — declare `postgres pg { database app_db }` + `env common` in the Forkfile, add the `/api/db` view to `hello/app.py` ("append to `app.py`"), `uv add "psycopg[binary]"`, `slipfork up`, `curl`.
3. SvelteKit front — `npx sv create front` ("next to `hello/`"), `front/Dockerfile`, then the `frontend` image + `front` service in `hello/Forkfile`, and change the API route to `/api`; explain one origin (no CORS).
4. Fork — `fork try-it`, `status`, `down`, `drop`.

Keep the "What this says" key lists and the Dockerfile↔Forkfile paragraphs, the ≤2-sentence prose, the ≤80-char code lines, and the accuracy rules (`dev` needs `WORKDIR`, `on dev: stage dev`, unique service ids, unconditional ports).

# Acceptance

- Step 1 creates the project and code **before** either config file appears; every snippet says which file it belongs to (exact relative path).
- Intro matches the owner's framing (can be lightly tightened, no marketing).
- No `pip` in the tutorial; uv image pattern used.
- `make docs-check` green; commit `[M3.208] ...` with `docs/tutorial.md` only, done, no push.
