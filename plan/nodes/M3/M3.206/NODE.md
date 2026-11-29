---
id: M3.206
title: "Dockerfile.docs: install zensical with uv, not pip"
kind: task
status: done
owner: implementer
priority: 3
depends_on: []
paths: [Dockerfile.docs, Forkfile]
attempts: 1
max_attempts: 3
escalation: none
created: "2026-11-29T15:05"
updated: "2026-11-29T15:22"
---

# Problem

`Dockerfile.docs` installs zensical with `pip install --no-cache-dir zensical`, which drags pip's root warning and its own resolver into our own dogfooded image. The owner: "Come on let's use uv."

# Fix

Use uv exactly like the rest of the project's images:

```dockerfile
FROM python:3-slim AS dev

# uv installs the docs toolchain
COPY --from=ghcr.io/astral-sh/uv:latest /uv /uvx /bin/
RUN uv pip install --system zensical

# `dev` mounts the checkout here
WORKDIR /docs

CMD ["zensical", "serve", "--dev-addr", "0.0.0.0:8000"]
```

- Keep `AS dev` (the Forkfile's `on dev: stage dev` needs the alias).
- No repo `COPY` (the dev mount provides `zensical.toml` + `docs/`).
- Prefer `uv pip install --system` so `zensical` lands on `PATH` without touching `HOME`/`PATH`; if you choose `uv tool install`, set `PATH` explicitly and say so.
- No `pip`, no pip warnings in the build log.

# Acceptance

- On a private Btrfs tree (never `do_vm.py sync`, never `~/demo`): `make docs-serve` rebuilds the `docs` image with uv, the build log has no pip invocation, and `curl -H 'Host: slipfork.localhost'` returns the docs page; `make docs-stop`; clean up.
- `make docs-check` green; commit `[M3.206] ...` with `Dockerfile.docs` (+ `Forkfile` only if the run command changes), done, no push.
