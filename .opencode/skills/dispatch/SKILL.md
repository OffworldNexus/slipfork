---
name: Dispatch & Triad Review Gate
description: How Slipfork agents spawn subagents, run the parallel Triad Review Gate (review-arch + review-tests + review-ux), filter cosmetic nits into at most 1 consolidated fix pass, turn worker blockers into kind:human issues that block only their dependents, and escalate cleanly without RESULT.md bloat.
---

# Dispatch Protocol & Triad Review Gate

## Routing Table

| Agent | Tier / Model | Responsibility | Can spawn |
|---|---|---|---|
| `conductor` | `claude-agent/sonnet#high` | Top-level loop over the GitHub milestones: one `lead` per ready epic, merges green PRs, triage, async owner questions, release PRs. Never edits code/docs. | `lead`, `planner`, `strategist`, `architect`, `expert`, `researcher`, `writer`, `implementer`, the 3 reviewers, `curator` |
| `lead` | `claude-agent/sonnet#high` | Owns one epic (`EPIC=#<n>`): worktree, branch, tasks, PR. `execute -> Triad Review Gate -> explicit-path commit`, <= 1 fix pass, slice checks per task, full workspace check at the epic gate. | `lead`, `implementer`, `writer`, the 3 reviewers, `planner`, `researcher`, `architect`, `expert`, `strategist` |
| `planner` | `claude-agent/haiku#high` | Slices epics into 2–6 coarse vertical sub-issues with `file:line` context and blocked-by edges on shared wiring; triages. | `researcher`, `explore` |
| `implementer` | `claude-agent/haiku#high` | One vertical code/UX slice + consolidated real lab E2E tests in 4–7 batched calls. Blocks on missing specs; splits if >= 4 subsystems. Never commits. | `explore`, `researcher` |
| `writer` | `claude-agent/haiku#high` | Upstream-grounded `specs/*.md` and visual `README.md`/`docs/` pages (`owner:writer`). Never commits. | `explore`, `researcher` |
| `researcher` | `claude-agent/haiku` | Btrfs ioctls, namespaces/process groups, OSPP/runner specs -> `.opencode/LESSONS.md` & `specs/`. | `explore` |
| `review-arch` | `claude-agent/haiku` | **Triad #1:** Constructor IoC/DI, single composition root, cohesive structs `<= 500` LOC, canonical module ownership, zero single-impl mock traits. | — |
| `review-tests` | `claude-agent/haiku` | **Triad #2:** zero mocks (except the OSPP loopback ref server), consolidated lab E2E boots, algorithm-only unit tests, 0%-covered fallback deletion. | — |
| `review-ux` | `claude-agent/haiku` | **Triad #3:** ANSI hierarchy + `NO_COLOR`/`--json` purity, live progress on `> 200ms` ops, dynamic column widths, visual docs, zero vaporware. | — |
| `architect` | **expensive** (`claude-agent/opus#medium`) | DX surfaces, upward Constructor DI architecture inline in `specs/`, `direction-challenge` resolution proposals. | `researcher`, `review-arch`, `review-ux`, `explore` |
| `strategist` | **expensive** (`claude-agent/opus#medium`) | Milestones + charters + `specs/`, milestone gates, scorched-earth replans. | `planner`, `researcher`, `writer`, the 3 reviewers, `explore` |
| `expert` | **expensive** (`claude-agent/opus#high`) | Last resort for hard namespace, `-pgid` reaping, Btrfs CoW or Rust concurrency bugs. | `explore`, `researcher` |
| `curator` | **expensive** (`claude-agent/opus#high`) | Scheduled pass: coverage-proven dead code, owner-intent check, factorisation, debt and flake hunt. | `implementer`, `researcher`, the 3 reviewers, `explore` |

## Parallel Triad Review Gate (per task)

`lead` runs the slice checks (skill `git-workflow`) and spawns **all 3 reviewers in parallel**
against `<base>`: `review-arch`, `review-tests`, `review-ux`.

- **`SPEC_BLIND_SPOT` or `MISSING_INPUT`:** stop that task: open a `kind:human` issue
  (`human:decision` or `human:input`) with options and a recommendation, add the blocked-by edge,
  label the task `status:blocked`, and continue the epic's other tasks — or comment
  `Escalated to architect:` when it is a design crossroads the specs can settle. Never retry cheap
  workers to invent a workaround, and never stop the whole loop for one question.
- **Anti-churn triage (`<= 1` fix pass):** discard cosmetic or contradictory nits (casing
  bike-shedding, unrequested renames, `RESULT.md` demands); dispatch **at most 1** consolidated
  `<= 40`-line fix brief for real `BLOCKER`/`MAJOR` defects. A hard systems defect that survives it
  goes to `expert`.
- **The full workspace check runs once** at the epic gate (and milestone/release gates).

## Brief Template (Parent -> Worker)

```text
ROLE: you are <implementer|writer|...> for Slipfork issue #<n> "<title>".
WORKTREE: <absolute path>; CARGO_TARGET_DIR=/var/tmp/<branch>-target. Work only there: every
file path you read, edit or pass to a command is absolute under it, never the conductor's main
checkout (/home/remy/offworld-nexus/slipfork itself).
GOAL / CONTEXT / PATHS / ACCEPTANCE: <pasted from the issue; workers never run gh>
ATTEMPT: <n>. <If a fix pass: the consolidated <= 40-line list of genuine defects only>
SCOPE: touch ONLY the Paths. Write NO RESULT.md.
LAWS: True Constructor IoC/DI (zero globals, zero single-impl mock traits), extend the canonical
module, zero mocks except the OSPP loopback ref server, rich ANSI/spinner/dynamic-width UX, block
immediately on missing external specs.
DO NOT: git add/commit/push, gh, read .env.
REPORT: reply ONLY with the report block below.
```

## Report Template (Worker -> Parent)

```text
STATUS: done | needs_split | blocked | failed
BLOCK_KIND: none | missing-input | direction-challenge | compat-question
ISSUE: #<n>
SUMMARY: <2-4 lines>
EVIDENCE: <commands run + exit status / test counts>
FILES: <changed paths, comma-separated>
FOLLOWUPS: <out-of-scope findings, one line each, or none>
BLOCKER: <if blocked/failed: exact missing input or DI conflict + options + recommendation>
SPLIT: <if needs_split: 2-4 crate-DAG-ordered vertical slices>
RELEASE_READY: <optional: version, from a milestone gate>
```

## Escalation ladder

| Trigger | Action |
|---|---|
| Genuine `BLOCKER`/`MAJOR` after triage | One consolidated fix pass to the cheap owner. |
| The fix pass fails, or the same defect repeats | `Escalated to expert: <reason>.`, dispatch `expert`. |
| `expert` fails | Task `status:blocked` with the cause; conductor asks `strategist` to replan the epic. |
| `needs_split` | `planner` adds 2–4 sub-issues under the task. |
| Design crossroads (`owner:architect`) | `architect`, then `strategist` acceptance. |
| Owner question (`BLOCK_KIND` != none) | `kind:human` issue blocking only the dependent issue. |
| Milestone gate | `strategist`, always. |
