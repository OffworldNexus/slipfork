---
name: Issue tracker (GitHub)
description: How Slipfork tracks work in GitHub issues on OffworldNexus/slipfork — milestones + kind:milestone charters, epics and tasks as native sub-issues, native blocked-by edges, status/kind/owner/area labels, the body template, kind:human owner questions (missing-input, direction-challenge, compat-question, release-gate), and the exact gh commands. Load before reading or changing any work item.
---

# GitHub issue tracker (`OffworldNexus/slipfork`)

GitHub is the single source of truth for what is planned, in progress, blocked and done. There is
no local plan (the old `plan/` tree lives in git history only). The issue is the log: one short
comment per state change.

## Model

| GitHub object | Meaning |
|---|---|
| Milestone (`M3`, `M4`, `M5`) | One roadmap step and its version; its description holds the exit criteria. |
| Issue `kind:milestone` | The milestone's charter. Its sub-issues are the epics. One per milestone. |
| Issue `kind:epic` | A feature: **one branch, one worktree, one PR** into `develop`. Its sub-issues are the tasks. |
| Issue `kind:task` | One coarse vertical slice: one worker pass, one commit on the epic branch. |
| Issue `kind:bug` | Something shipped is broken. A standalone bug gets its own branch and PR. Flaky tests and CI legs are bugs, top priority. |
| Issue `kind:human` | A question, input or review for the owner (the human inbox). |
| "Blocked by" relationship | A real dependency, including serialized shared wiring (`cli.rs`, `main.rs`, `Cargo.toml`). Actionable only when every blocker is closed. |
| Closed `completed` / `not planned` | Done / superseded or dropped, always with a comment saying why or by what. |

## Labels

- **Status** (exactly one on every open epic/task/bug): `status:triage`, `status:ready`,
  `status:active` (a branch exists), `status:review` (PR ready), `status:blocked` (comment says on what).
- **Kind:** `kind:milestone`, `kind:epic`, `kind:task`, `kind:bug`, `kind:human`.
- **Owner:** `owner:implementer`, `owner:writer` (specs, README, docs), `owner:researcher`,
  `owner:architect`, `owner:expert` (expensive tier), `owner:human` (only the owner can do it).
- **Area:** `area:forkfile`, `area:world`, `area:image`, `area:daemon`, `area:ingress`, `area:cli`,
  `area:ospp`, `area:plugin`, `area:editors`, `area:packaging`, `area:docs`, `area:ci`, `area:harness`.
- **Human inbox** (always with `kind:human`, `owner:human`): `human:input` (a worker's
  `missing-input`: an external spec, credential or host fact), `human:decision`
  (`direction-challenge` or `compat-question`), `human:review` (a release gate or an owner review).

Agents never pick up an issue labelled `owner:human`, `status:triage`, or with no status label.

## Body template (epic, task, bug)

```markdown
## Goal
One or two sentences of user-visible outcome.

## Context
- `crates/slipfork-forkfile/src/lower.rs:120` — extend `Lowerer::resource`, the canonical owner
- Spec: specs/01-forkfile.md §Resources

## Paths
`crates/slipfork-forkfile/src/**`, `crates/slipfork-forkfile/tests/**`

## Acceptance
- [ ] <observable behaviour + the exact command that proves it>
- [ ] slice checks green (task) / CI `lint-test` and `live` green on the PR (epic gate, skill `dispatch`)
```

`## Paths` is enforced: `tools/critical_guard.py --base <sha> --issue <n>` lets a slice modify or
delete an existing protected critical test only when a glob there covers it. Dependencies are never
written in the body: use the native relationship.

## Commands

```bash
R=OffworldNexus/slipfork
# What is actionable, oldest first, in a milestone; bugs anywhere
gh issue list -R $R --milestone "<title>" --label status:ready --search "sort:created-asc -label:owner:human" --json number,title,labels
gh issue list -R $R --label kind:bug --label status:ready --json number,title
# A tree and its blockers
gh api repos/$R/issues/<n>/sub_issues --jq '.[] | "\(.number) \(.state) \(.title)"'
gh api repos/$R/issues/<n>/dependencies/blocked_by --jq '.[] | "\(.number) \(.state)"'
# Start / block / done
gh issue edit <n> -R $R --remove-label status:ready --add-label status:active
gh issue edit <n> -R $R --remove-label status:active --add-label status:blocked
gh issue comment <n> -R $R --body "Blocked: <exact cause>. Unblocks when <condition>."
gh issue comment <n> -R $R --body "Done in <sha>: <≤ 5 lines>. <checks>."
gh issue close <n> -R $R --reason completed
gh issue close <n> -R $R --reason "not planned" --comment "Superseded by #<m>: <why>."
# Create a task under an epic, then declare that it is blocked by <dep>
gh issue create -R $R --parent <epic> --milestone "<title>" \
  --label kind:task,status:ready,area:cli,owner:implementer --title "<title>" --body-file - <<'EOF'
...
EOF
gh api -X POST repos/$R/issues/<n>/dependencies/blocked_by -F issue_id="$(gh api repos/$R/issues/<dep> --jq .id)"
# Ask the owner (conductor or lead), then block the waiting issue on it
gh issue create -R $R --label kind:human,owner:human,human:decision --title "Q: <short question>" --body-file <f>
gh issue list -R $R --label kind:human --state open --json number,title,comments
```

## Escalations

Calling an expensive agent (`architect`, `strategist`, `expert`) is recorded as one comment on the
issue it is for: `Escalated to <agent>: <reason>.` Keep it rare: crossroads, gates, or a cheap
attempt that failed twice on the same genuine defect. The curator's scheduled pass needs none.

## Rules

- Only `conductor`, `lead`, `planner`, `strategist` and `curator` write to issues. Workers report
  to their parent, which turns `FOLLOWUPS` lines into `status:triage` issues.
- Comments are short: what changed, the commit, the check that proves it. No pasted diffs or logs.
- Out-of-scope discoveries become a new issue (never silently fixed, never lost).
- An owner answer is a comment on the `kind:human` issue: the conductor applies it, comments
  `Applied in #<n>.`, and closes it.
- Never put secrets, customer data or private client/sibling repository names in issues.
