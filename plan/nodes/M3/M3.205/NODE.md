---
id: M3.205
title: "run: does not expand .KEY despite specs/01:179 (DOCS_ORIGIN produced .DOCS_ORIGIN)"
kind: task
status: done
owner: implementer
priority: 3
depends_on: []
paths:
  - "crates/slipfork-forkfile/src/**"
  - "crates/slipfork-world/src/boot/**"
  - "crates/slipfork/src/daemon/**"
  - crates/slipfork/src/compose.rs
  - "crates/slipfork/src/cli/**"
  - "crates/slipfork/tests/**"
  - docs/forkfile.md
  - "specs/01-forkfile.md"
  - tools/do_vm.py
  - tools/tests/test_do_vm.py
attempts: 1
max_attempts: 3
escalation: none
created: "2026-11-29T14:58"
updated: "2026-12-01T16:34"
---

# Problem

`M3.204`'s dogfooded docs world needed the world origin inside a service command and found that `run:` does **not** expand `$env.KEY`: `$env.DOCS_ORIGIN` became the literal `.DOCS_ORIGIN`. Shell-style `$KEY` works.

`specs/01-forkfile.md:179` documents `$env.KEY` expansion for service commands and hooks, so this is a spec/implementation mismatch (either the expansion is missing, or `$env.` is parsed by the shell and the documented syntax is wrong).

# Fix

- Decide the truth: if `$env.KEY` is the documented contract, implement it (parse it in the command interpolator like `$port`, before the shell sees it) and test it for `run:` and hooks.
- If the shell should own it, remove the `$env.KEY` claim from `specs/01` and `docs/forkfile.md`, document `$KEY` (the env is already in the process), and add a diagnostic when a literal `$env.` survives into argv.
- Keep `$port` expansion unchanged; no double-expansion of `$` that the shell needs.

# Acceptance

- `run: echo $env.DOCS_ORIGIN` renders the resolved value (or fails with the documented remedy if the syntax is dropped).
- One test per form (service `run:`, `before-start`/`pre-deploy` hook), plus a literal-`$` escape test if one exists.
- Specs and docs agree with the shipped behaviour; `make check`; commit `[M3.205] ...`, done, no push.
