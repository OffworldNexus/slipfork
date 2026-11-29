---
id: M3.213
title: "Tutorial: Dockerfile rationale (no Docker at runtime) + the developer/Slipfork responsibility split"
kind: task
status: done
owner: "doc-writer"
priority: 3
depends_on: []
paths: [docs/tutorial.md]
attempts: 0
max_attempts: 3
escalation: none
created: "2026-11-29T18:23"
updated: "2026-11-29T18:23"
---

# Owner rejection

The section "The image is the OS, the Forkfile is the project" is rejected: "This section's message is kind of pointless, I don't understand what you're trying to say, and it's boring banalities."

# Replace it with the actual message

1. **Why Dockerfiles:** we use them because people already know them and there are plenty of useful base images — but **Slipfork never uses Docker**. Make that explicit and unambiguous (no Docker daemon, no containers: the image layers are unpacked and the processes run natively under `crun` on Btrfs).
2. **The split of responsibilities:**
   - You, the developer, create an **environment for the project** from a `Dockerfile` — base image, system packages, runtime.
   - You describe what **infrastructure the project needs** in the `Forkfile` — services, ports, routes, PostgreSQL/Redis/S3, env, hooks.
   - Slipfork's job is to build that environment and create that infrastructure for you.

# Shape

- 3–5 short sentences, no analogies, no banalities, no "the image is the OS" framing.
- Keep the honest note that the `Dockerfile` is the base environment and the Forkfile does dependencies/build/run if it still reads true, but do not restate it three times.
- Do not touch the later steps except to remove any sentence that repeats the deleted framing.

# Acceptance

- The section states the Dockerfile rationale (familiar + base-image ecosystem, **no Docker runtime**) and the developer/Slipfork split in the owner's terms.
- No leftover "image is the OS" wording anywhere in `docs/tutorial.md`; `make docs-check` green.
- Commit `[M3.213] ...` with `docs/tutorial.md` only, done, no push.
