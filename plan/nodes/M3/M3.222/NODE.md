---
id: M3.222
title: "Tutorial step 5: teach features hands-on first (list, off, reset, -F) then leverage for dev/prod stages"
kind: task
status: done
owner: "doc-writer"
priority: 3
depends_on: []
paths: [docs/tutorial.md]
attempts: 0
max_attempts: 3
escalation: none
created: "2026-11-29T18:47"
updated: "2026-11-29T18:50"
---

# Owner direction

Step 5's features section is a bullet list of claims. The owner wants hand-holding, in this order:

1. **Show you can list features** (`slipfork features`), with the actual table output.
2. **Show you can turn them on and off** — persisted (`slipfork features -dev`, `reset`) and per command (`-F -dev`, `-F +seed`).
3. **Then say we're going to leverage this** to have dev-specific configuration — stages, `on dev`, `@uv`/`@pnpm` prequels, `--reload`.

# Real output (verify against `crates/slipfork/src/commands/features.rs`)

The table is four columns: icon, `FEATURE`, `STATE`, `IMPLIES`; active rows use `●`/`active`, inactive `○`/`inactive`, and a trailing `IMPLIES` cell (e.g. `dev → mail`). After a change it also prints the persisted summary and a `next:` line. Capture the real shapes (don't invent spacing; use a plain `NO_COLOR` sample).

# Shape for step 5

- Open the features part with the CLI demo:
  ```console
  $ slipfork features
  ```
  then one sentence: this is the resolved set for this world.
- Then turning one off:
  ```console
  $ slipfork features -dev
  ```
  with one sentence that it persists in `.slipfork/features.json` for the next command; show `reset` as the way back.
- Then the per-command form:
  ```console
  $ slipfork up -F -dev
  ```
  one sentence: same switch, one command only, nothing written.
- **Then** the payoff: "with a switch we can keep dev-only configuration in the same files" → the `Dockerfile` stages (`base`/`dev`/`prod`), `on dev: stage dev`, `on dev { … }` (`--reload`, the front, the prequels) and `-F -dev` producing the production shape.
- Keep the concept bullets that still add information (expression forms `!dev`/`dev & mail`, groups imply members, declaring `features { seed }`), but move them after the demo and cut duplicates.

# Acceptance

- A reader can copy `slipfork features`, see the list, toggle `-dev`, `reset`, and understand why the stages exist — in that order.
- Samples are the real output shape; claims match `docs/cli.md`/`features.rs`; no duplicated bullets.
- `make docs-check` green; commit `[M3.222] ...` with `docs/tutorial.md` only, done, no push.
