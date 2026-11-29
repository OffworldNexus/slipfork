---
id: M3.221
title: "Tutorial: remove the last shell chain (cd && pnpm install && cd) and prove no run: uses &&"
kind: task
status: done
owner: "doc-writer"
priority: 3
depends_on: []
paths: [docs/tutorial.md]
attempts: 1
max_attempts: 3
escalation: none
created: "2026-11-29T18:44"
updated: "2026-11-29T18:45"
---

# Problem

The owner reacted to `run: pnpm install --frozen-lockfile && pnpm dev --host …` — exactly the shell-chain syntax `@pnpm` exists to remove. The Forkfile lines are already `@pnpm exec vite dev …` (steps 3 and 5), but one shell chain remains in a console block:

```console
$ cd front && pnpm install && cd ..
```

# Fix

- Replace it with a single command, e.g. from `hello/`: `$ pnpm --dir front install` (writes `front/pnpm-lock.yaml`, which the prequel later installs from).
- Grep-check the whole tutorial: **no `&&`, `;`, or `|` inside any `run:` value**; the only shell chaining allowed is in scaffold console blocks, and even there prefer one command.
- Keep `@uv`/`@pnpm` usage in steps 1/3/5 untouched.

# Acceptance

- `grep -n "run:.*&&" docs/tutorial.md` is empty; the console setup is one command per line.
- `make docs-check` green; commit `[M3.221] ...` with `docs/tutorial.md` only, done, no push.
