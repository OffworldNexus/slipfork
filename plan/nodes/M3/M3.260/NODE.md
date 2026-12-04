---
id: M3.260
title: "Home demo and Getting started use FastAPI (uvicorn), not a raw WSGI app"
kind: task
status: done
owner: "doc-writer"
priority: 3
depends_on: []
paths:
  - docs/index.md
  - README.md
  - "docs/casts/**"
  - .github/brand/demo.gif
  - plan/nodes/M3/M3.245/provenance.txt
attempts: 0
max_attempts: 3
escalation: none
created: "2026-12-04T13:19"
updated: "2026-12-04T13:34"
---

# Owner direction
The asciinema demo is much better. Switch it, and the home page's Getting started, from a raw WSGI app under granian to FastAPI, so it matches the tutorial and doesn't confuse people.

# Change
- Getting started: `uv add fastapi uvicorn`; `main.py` is a minimal FastAPI app (one GET / returning a short text or JSON line that the curl shows); the Forkfile run is `@uv run uvicorn main:app --host 0.0.0.0 --port $port` (no --reload on the home page). Dockerfile unchanged unless needed.
- Re-take the recording (same improved setup as M3.258: colours, 40rem cap, autoplay, speed, no :set paste, Forkfile edited first, slipfork user in ~/hello, current release binary), re-splice the full real slipfork up and curl outputs, re-render the README GIF once with pinned agg, update provenance. Leak checks as before.
- Keep the page's prose; only adjust sentences that named granian/WSGI. The README's Getting started pointer stays consistent.

# Acceptance
- No granian/wsgi/start_response left in docs/index.md, README.md or the cast; the start row shows the full uvicorn command; curl output is the FastAPI response.
- make docs-check green; screenshots light/dark; commit [M3.260]; done; no push.
