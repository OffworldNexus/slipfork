---
id: M3.211
title: "Tutorial: image = OS/runtime, Forkfile = deps/build/run; stages and arg only in a step-5 advanced section"
kind: task
status: done
owner: "doc-writer"
priority: 3
depends_on: []
paths: [docs/tutorial.md]
attempts: 1
max_attempts: 3
escalation: none
created: "2026-11-29T18:15"
updated: "2026-11-29T18:19"
---

# Owner direction (verbatim intent)

"If we're not going to do anything with the port arg… let's not put it. I think we should split the concern. Start by explaining that the world gets built on top of Docker images because it's convenient to be based on OCI registries but on the other hand for development purposes the goal is only to build the operating system itself and create an environment for the code to be running in. The configuration you're gonna write in the Forkfile will install the dependencies, build the code and start the server. Then you can introduce at a later stage the idea that you can have a different stage for prod and for dev, both based on the same base, and that you can for example add/remove the dev feature to see one or the other. But that obviously if you run the dev mode you'll get HMR and so on and if you run the prod mode you'll get a built thing. So I guess those are steps to explain beyond step 4. Meaning in step one there is no nothing of arg, no notion of stage. This comes later."

# Restructure `docs/tutorial.md`

1. **Model paragraph near the top** (before step 1): an image is the operating system + runtime your code needs, built from a Dockerfile and pulled/built as OCI layers; the `Forkfile` is where the world installs dependencies, builds and starts the service — for development that's all it should do. Keep it to ~4 sentences.
2. **Step 1 loses `ARG port` and every stage keyword.** `hello/Dockerfile` is just:
   ```dockerfile
   FROM python:3.13-slim

   # uv is the dependency manager and runner inside the world
   COPY --from=ghcr.io/astral-sh/uv:latest /uv /uvx /bin/

   # `dev` mounts your live checkout here
   WORKDIR /project
   ```
   and the `Forkfile` has no `stage`/`arg`:
   ```forkfile
   # forkfile: 0.1

   image hello . {
     service web {
       port 8000
       route /

       on dev {
         run: @uv run uvicorn app:api --reload --host 0.0.0.0 --port $port
       }
     }
   }
   ```
   (`on dev` stays because `@uv` is a boot-time sync prequel; that is feature gating, not a stage.)
3. Steps 2 (PostgreSQL) and 3 (SvelteKit front) also stay stage-free.
4. **Step 4 stays the fork.**
5. **New step 5 (after the fork): "One base, prod and dev"** — same base image, `FROM base AS dev` (mount + HMR) and `FROM base AS prod` (COPY, `uv sync --no-dev --frozen`, `CMD`), `on dev: stage dev`; explain `-F -dev` runs the prod stage and `-F dev` restores HMR, and where a build-time `arg` belongs (only here, when a value must be baked).

# Keep

- Every snippet names its exact file path; "What this says" lists per step; one Dockerfile↔Forkfile paragraph per step; ≤2-sentence prose; ≤80-char code; `make docs-check` green.
- Step 1's flow stays code-first (init, `app.py`, run it, then Dockerfile, then Forkfile, then `slipfork up`).

# Acceptance

- No `ARG`, no `AS dev`, no `stage` before step 5; the intro model paragraph is present.
- Step 5 explains dev vs prod stages and `-F -dev` accurately (verify with `docs/cli.md`/`specs/01`; `-F -dev` drops the dev feature, and the stage picked is the default/final stage).
- `make docs-check` green; commit `[M3.211] ...` with `docs/tutorial.md` only, done, no push.
