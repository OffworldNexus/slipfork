---
name: Git & PR Workflow
description: One branch, one worktree and one PR into develop per epic (or standalone task/bug), named after its issue; explicit file staging; per-slice checks plus CI green as the epic gate; the conductor merges green PRs through .opencode/bin/merge-pr; release/<version> PRs carry only the version bump and are merged and tagged by the owner.
---

# Git & PR Workflow

```mermaid
flowchart LR
  E["epic #42 status:ready"] -->|lead| W["worktree .worktrees/42-fork-gc<br/>branch 42-fork-gc from origin/develop"]
  W -->|one commit per task| P["PR into develop: Closes #42"]
  P -->|epic gate: acceptance| R["PR ready, #42 status:review"]
  R -->|CI green: conductor runs merge-pr| D[develop]
  D -->|milestone gate RELEASE_READY| V["release/0.3.0 PR: version + dated CHANGELOG"]
  V -->|owner merges, tags v0.3.0| PUB["packages.yml publishes"]
```

1. **Places:** the main checkout (`/home/remy/offworld-nexus/slipfork`) is the conductor's own
   working directory: it stays on `develop`, clean and current, and nobody develops in it. Only the
   conductor runs `git switch develop`, `git pull --ff-only`, `git fetch origin --prune --tags` and
   `git restore -- <explicit files>` there; every other agent never edits, commits, switches or
   leaves files there. One worktree per branch at `.worktrees/<branch>` (gitignored, on disk). Cargo
   builds use `CARGO_TARGET_DIR=/var/tmp/<branch>-target`, removed after the epic gate or merge.
   Workers get absolute worktree paths; before reporting, the lead checks
   `git -C /home/remy/offworld-nexus/slipfork status --short` prints nothing.
   `.worktrees/_develop` is the read-only develop checkout: detached at `origin/develop`, created by
   the conductor (`git worktree add --detach .worktrees/_develop origin/develop`) and refreshed at boot
   and after each merge. Planners, strategists, researchers, curators and the conductor read repo
   files there, never from the main checkout (it may sit on another branch) or a stale lead worktree.
   Nobody edits or commits in it, and it is never removed.
2. **Branches and PRs:** `<issue>-<slug>` (e.g. `42-fork-gc`), from `origin/develop`, one PR per
   epic into `develop`, title = the epic's title, body starting `Closes #<epic>` and listing the
   tasks. A draft while tasks remain (a standalone task or bug opens ready); ready after the epic
   gate. If `develop` moved: `git -C <worktree> merge origin/develop`, never a rebase.
3. **Merging:** the `conductor` merges feature PRs with `.opencode/bin/merge-pr <n>` (one at a time)
   as soon as CI is green; the script refuses drafts, red or pending checks, conflicts, a "changes
   requested" review and `release/*` heads. PRs never wait for a human review to merge. It also
   refuses when the PR and `origin/develop` changed a common file (its lead merges `origin/develop`
   into the branch, re-runs, pushes) and while develop's latest completed CI run is red
   (`MERGE_PR_ALLOW_RED=1` is the conductor's override for a fix PR); after each merge the next PR is
   re-checked, one at a time.
4. **Releases:** `release/<version>` PRs contain only the version bump (`Cargo.toml`, `Cargo.lock`,
   `packages/opencode-slipfork/package.json`) and the dated `CHANGELOG.md` that `tools/changelog_release.py` assembles from `changelog.d/`. The owner merges them and creates
   the annotated `v<version>` tag; `packages.yml` publishes on the tag. Feature PRs never change the
   version; they add a `changelog.d/<issue>-<slug>.md` fragment and never edit `CHANGELOG.md`.
5. **Who commits and pushes:** `lead` (its epic branch), `architect`/`strategist`/`curator` (their
   own branch), `conductor` (release PRs, or a push a lead was denied). Workers never run
   `git add`, `git commit`, `git push` or PR mutations (denied in their agent files).
6. **Explicit staging:** `git -C <worktree> status --short` first, then
   `git -C <worktree> add -- <explicit files>`; never `git add .`, `-A` or broad globs.
7. **Checks:** the per-task test gate (CI-first) is defined once, in skill `dispatch` (Lead standard
   procedure, item 5); this skill does not repeat it. The epic gate is the epic's
   `## Acceptance` commands and its `changelog.d/` fragment; the lead then reports, and `merge-pr`
   demands every CI check green. Milestone and release gates run the full workspace check
   (`cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`)
   and `guard.py`, once.
8. **Commits:** message written to a file, `git -C <worktree> commit -F <file>`:
   `<title> (#<task>)`, 2–4 lines of what and why, `Reviewed-by:` naming only reviews that ran on
   that diff. Push as its own call: `git -C <worktree> push -u origin <branch>` (a bare `git push`
   is denied: it targets whatever branch is checked out).
9. **Shell:** run each `git commit`, `git push`, `gh pr ...` and `merge-pr` as its own call. Write commit,
   PR and issue text with the file-write tool, never a heredoc: a denied command named in the text
   gets the whole call refused. Use literal paths in `rm`, `git -C` and `cd`. Remove a worktree with
   `git worktree remove`, never `rm -rf`. After changing permissions,
   `uv run --no-project .opencode/bin/check-permissions.py` must pass.
10. **Never:** push to `develop`, force-push, delete remote branches (except the conductor's `ci/*`
   probes), create tags, run `gh pr merge` directly, or rewrite history (`reset --hard`, `rebase`,
   `commit --amend`, `checkout --`, `clean`, `stash`).
