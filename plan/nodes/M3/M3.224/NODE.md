---
id: M3.224
title: "Drop expensive-tier budget tracking (plugin, plan/BUDGET.*, status line)"
kind: task
status: done
owner: implementer
priority: 3
depends_on: []
paths:
  - ".opencode/plugins/autopilot/**"
  - .opencode/commands/status.md
  - .opencode/agents/conductor.md
  - tools/plan.py
  - "tools/tests/**"
  - plan/BUDGET.json
  - plan/BUDGET.md
  - AGENTS.md
  - plan/AUTOPILOT
attempts: 0
max_attempts: 3
escalation: none
created: "2026-12-01T14:36"
updated: "2026-12-01T14:37"
---

# Problem
The owner no longer wants expensive-tier budget tracking. It is not relevant anymore.

# Fix (scorched earth, pre-1.0)
- Delete `.opencode/plugins/autopilot/budget.ts` and remove its wiring from `index.ts` (no `ExpensiveBudget`, no denial of expensive subagents, no BUDGET.md writing).
- Delete `plan/BUDGET.json` and `plan/BUDGET.md`. Remove the `budget` lookup and the `expensive spent` clause from `plan.py state`; keep the escalation count.
- Remove budget mentions from `.opencode/commands/status.md`, `.opencode/agents/conductor.md` (boot step 4), and the `BUDGET.json` row in `AGENTS.md`.
- Keep `plan/ESCALATIONS.md` and the `escalate` verb: escalation history is still useful, only the spend cap goes.
- No compatibility shims or deprecated aliases.

# Acceptance
- `grep -rni "budget\.ts\|BUDGET.json\|expensive spent\|ExpensiveBudget" --exclude-dir=node_modules` finds nothing outside plan/JOURNAL.md history.
- `uv run --no-project tools/plan.py validate` and `state` succeed; `pytest -q tools/tests` green.
- Commit `[M3.224] ...` with explicit paths, done, no push.
