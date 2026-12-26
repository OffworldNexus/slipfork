---
name: Dispatch & Triad Review Gate
description: How Slipfork agents spawn subagents, run the lead standard procedure (CI-first test gate, diff-scoped Triad Review Gate), filter cosmetic nits into at most 1 consolidated fix pass, turn worker blockers into kind:human issues that block only their dependents, and escalate cleanly without RESULT.md bloat.
---

# Dispatch Protocol & Triad Review Gate

## Routing Table

| Agent | Tier / Model | Responsibility | Can spawn |
|---|---|---|---|
| `conductor` | `claude-agent/sonnet#high` | Top-level loop over the GitHub milestones: one `lead` per ready epic, merges green PRs, triage, async owner questions, release PRs. Never edits code/docs. | `lead`, `planner`, `strategist`, `architect`, `expert`, `researcher`, `writer`, `implementer`, the 3 reviewers, `curator` |
| `lead` | `claude-agent/sonnet#high` | Owns one epic (`EPIC=#<n>`): worktree, branch, tasks, PR. `execute -> Triad Review Gate -> explicit-path commit`, <= 1 fix pass, budgeted checks per task, reports with CI pending. | `lead`, `implementer`, `writer`, the 3 reviewers, `planner`, `researcher`, `architect`, `expert`, `strategist` |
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

## Lead standard procedure

Standard lead rules apply to you and to every worker you brief: a brief names only the issue,
worktree, branch, paths, acceptance and what is task-specific. `<branch>` is `<n>-<slug>`.

1. **Build scratch:** every Cargo command runs with `CARGO_TARGET_DIR=/var/tmp/<branch>-target` and
   `-j2`, never a `target/` inside a worktree. Reviewers never build in it.
2. **Deletion:** `rm -rf` only literal paths you own (`/var/tmp/<branch>-target`, `/var/tmp/<branch>.diff`). Never a glob (a lead once ran `rm -rf /var/tmp/tmp*`), never a directory another run uses (a reviewer once deleted a shared target dir). Only `lead`, `conductor` and `curator` may delete under `/var/tmp`; reviewers and workers delete nothing there. A glob such as `rm -rf /var/tmp/*-target` is still admitted by the matcher; this rule forbids it.
3. **Commands and bodies:** PR, issue and commit text goes through the file-write tool into
   `/home/remy/offworld-nexus/slipfork/.opencode/state/` (gitignored, so it never dirties the main
   checkout), then `-F <file>` or `--body-file`; never a heredoc. Logs and scripts go to
   `/var/tmp/<branch>-target/`. The session scratchpad under `/tmp/claude-*` is denied: ignore it. One
   `git commit`, `git push`, `gh pr` or `merge-pr` per call. Workers never run `gh`, commit, push or read `.env`.
4. **Lab VM:** run live suites with `tools/do_vm.py suite [--repeat N] [--cold-store] -- <cargo test args>` (`--cold-store` reaps leaked daemons and resets the cold image store before each run; pass it for `slipfork/critical_status_live`, which asserts a cold cache; default off): one sync, one hold of `/var/tmp/slipfork-vm-gate.lock`, and `cargo test` as the `slipfork` suite user in the `do_vm.py test` environment, with the lab-daemon reap at the end. `run-synced -- <command>` is only the root-envelope escape hatch (one sync plus one command as root under one hold). Use one sync per hold (each sync restarts `slipfork.service`), never hold the gate idle, and never run two live gates across leads. `sync`, `test`, `suite`, `ssh` and `reap` take the gate themselves: no wrapper `flock`. Each branch has 45 VM minutes; `suite` refuses a spent branch. Then push: CI's `live` job runs every suite. Only a proof CI cannot give is worth `BLOCKER: vm-budget`. Reproduce under load only with a `trap 'kill 0' EXIT` (or `trap ... kill`) in the same shell that starts the load generators; `suite`/`run-synced` print the VM load at the start of the hold and reap orphaned busy loops at the end.
5. **Test gate (budgeted):** in the worktree run `uv run --no-project tools/test_plan.py plan --base <base>`
   and then each line it prints, **once**. It names the touched crates and at most 3 live suites from
   the diff. Add nothing to it: no `cargo test --workspace`, `make check` or extra live suite, however
   many crates the diff touches. CI runs the full suites on the PR: job `lint-test` (`make check`) and
   job `live` (every live suite, on real Btrfs). The one exception is a red CI job you cannot
   diagnose from its log. After a fix, rerun only what failed. Grep the saved `keep_log` log: a pipe
   through `grep`, `tail` or `head` drops the panic text. On a failure, paste the test name, panic text
   and `cut -d' ' -f1-3 /proc/loadavg` into the flake issue, unless keep_log names a host-resource
   failure: then quote its `pids:` line and file no flake issue.
6. **Review scaling:** write the diff once, `git -C <worktree> diff <base> > /var/tmp/<branch>.diff`,
   and give each reviewer that path and the issue number. Reviewers read the diff and only the files
   it touches. Spawn the union of the rows that match:

| Diff | Reviewers |
|---|---|
| tests only | `review-tests` |
| docs or specs only | `review-ux` |
| refactor, new module or any other code | `review-arch` + `review-tests` |
| any CLI output change | add `review-ux` |
| harness only (`.opencode/**`, `AGENTS.md`, `tools/**`) | `review-arch`; add `review-tests` if a test changed |

7. **Reports and waiting:** workers reply with the Report Template below; a lead returns <= 25 lines.
   **Nobody waits for CI.** Once the PR is ready, report `done` with `CI: pending` and end: the
   autopilot plugin watches the checks and wakes the conductor, which merges a green PR or resumes you
   on a red one. For a local command that finishes on its own, use one blocking `shell` call with a timeout.
8. **Merge:** `merge-pr` refuses drafts, conflicts, changes-requested reviews, a red develop, a file both the PR and develop changed since the merge base, and any red or pending check; act on the reason, never bypass it.
9. **Changelog:** a user-visible change adds its fragment `changelog.d/<issue>-<slug>.md` (format in `changelog.d/README.md`) and never edits `CHANGELOG.md`; every worker brief says so.
10. **New tests:** a regression check is an assertion in the journey that already boots that world. A
   new live suite or test binary needs a boot no journey has; `make guard` refuses one above the caps
   in `tools/test_budget.toml`, and raising a cap needs its reason in the PR body.
11. **Flakes:** find the cause by reading the failing log and the code, fix the wait or the race, then
   prove it with **one** `suite --repeat 10` hold (or 10 local runs). That is the whole proof: push it.
   No cause after 45 VM minutes or two attempts: make the test print what it waited for, comment the
   evidence, close the issue, and reopen it when CI shows it again. Never add a retry or skip the test.
12. **Follow-ups:** file a `status:triage` issue only for something a user would notice or that will
   break CI. Give it the milestone only when it is a defect in what ships; everything else has no
   milestone, so it never holds a release. Drop the rest: a nit is not an issue.

## Parallel Triad Review Gate (per task, diff-scoped)

`lead` runs the test gate (item 5 above), then spawns the reviewers that the diff kind selects
(item 6), **in parallel**, against the diff file.

- **`SPEC_BLIND_SPOT` or `MISSING_INPUT`:** stop that task: open a `kind:human` issue
  (`human:decision` or `human:input`) with options and a recommendation, add the blocked-by edge,
  label the task `status:blocked`, and continue the epic's other tasks — or comment
  `Escalated to architect:` when it is a design crossroads the specs can settle. Never retry cheap
  workers to invent a workaround, and never stop the whole loop for one question.
- **Anti-churn triage (`<= 1` fix pass):** discard cosmetic or contradictory nits (casing
  bike-shedding, unrequested renames, `RESULT.md` demands); dispatch **at most 1** consolidated
  `<= 40`-line fix brief for real `BLOCKER`/`MAJOR` defects. A hard systems defect that survives it
  goes to `expert`.
- **The full workspace run is CI's** on the PR (item 5). The strategist's milestone gate runs it
  locally on `develop`.

## Brief Template (Parent -> Worker)

```text
ROLE: you are <implementer|writer|...> for Slipfork issue #<n> "<title>". Standard lead rules apply.
WORKTREE: <absolute worktree path>; CARGO_TARGET_DIR=/var/tmp/<branch>-target. Work only under it, by absolute paths.
GOAL / ACCEPTANCE: <pasted from the issue>
PATHS: <globs; touch ONLY these>
ATTEMPT: <n>. <on a fix pass: the consolidated <= 40-line list of genuine defects only>
REPORT: reply ONLY with the Report Template block below.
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
