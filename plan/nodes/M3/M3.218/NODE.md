---
id: M3.218
title: "Tutorial: replace the confusing 'first four steps' rule with a simple roadmap sentence"
kind: task
status: done
owner: "doc-writer"
priority: 3
depends_on: []
paths: [docs/tutorial.md]
attempts: 0
max_attempts: 3
escalation: none
created: "2026-11-29T18:39"
updated: "2026-11-29T18:40"
---

# Owner rejection

Replace the paragraph ending "…so the first four steps stay free of project detail." It is confusing. The point is simply the progression of the tutorial:

> Over the next steps we build the `Dockerfile`/`Forkfile` duo gradually: first it only handles a local development environment, and in the last step it handles both local development and a deployed (production) build.

# Change

- Delete the confusing sentence(s) about "keep the Dockerfile to that base environment… first four steps stay free of project detail".
- Put the progression sentence in its place (1–2 sentences, same voice), so the reader knows where the tutorial is going without being told how many steps must stay "free of project detail".
- Keep the rest of the section ("why Dockerfiles without Docker", the developer/Slipfork split) intact; don't repeat the progression later.

# Acceptance

- The paragraph reads as a simple roadmap, not as a rule about what steps may contain; no jargon ("project detail") left.
- `make docs-check` green; commit `[M3.218] ...` with `docs/tutorial.md` only, done, no push.
