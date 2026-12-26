# Slipfork (`slipfork`): Engineering Constitution & Agent Rules

Slipfork (`0.1.0`) is a **DX-first copy-on-write Btrfs environment** for modern polyglot
applications and AI coding agents — *your cloud environment locally in a box; CI is the clutch*.
From a single `Forkfile`, Slipfork builds and runs your container images, databases, caches,
object buckets, and background workers behind one `.localhost` domain, **100% Docker-free** on
native Btrfs subvolumes and `crun`. `slipfork fork` clones code, dependencies, hash stamps, and
running databases together in milliseconds.

The clean-sheet contract is `specs/`: `01-forkfile.md` (the `# forkfile: 0.1` language),
`02-cli-ux.md` (visual status trees, live boot DAG, daily verbs), `03-under-the-hood.md` (Btrfs
layout, native image engine, per-service `crun` pods, single per-user daemon, `OSPP v1`, OpenCode
plugin). Root `TESTING_PLAN.md` is the only testing contract, and `.opencode/LESSONS.md` holds
hard-won host/kernel facts. Multi-distro Linux packaging (`.deb`, `.rpm`, pacman, APK + systemd)
is part of release scope, at parity with the sibling `tpmd` packaging.

Work is tracked in GitHub issues on `OffworldNexus/slipfork` (skill `issue-tracker`). When
`.opencode/state/AUTOPILOT` is `on`, the hierarchy runs unattended: `claude-agent/sonnet`
orchestrates (`conductor`, `lead`), `claude-agent/haiku` executes coarse vertical slices
(`implementer`, `writer`, `planner`, `researcher`) and runs the parallel **Triad Review Gate**
(the reviewers its diff kind selects: `review-arch`, `review-tests`, `review-ux`), and `claude-agent/opus` (`architect`, `strategist`,
`expert`, `curator`) handles upward architecture crossroads, milestone gates, hard kernel rescues
and the recurring dead-code / owner-intent curation pass.

---

## Five Non-Negotiable Engineering Laws

1. **True Constructor IoC/DI, Cohesive OOP & Canonical Module Ownership (`review-arch`):**
   - **Single Composition Root:** Only the `slipfork` CLI/daemon entry point and the
     `@slipfork/opencode` plugin entry point read `std::env` / `process.env`, probe `/proc`, or
     bind ambient OS sockets/filesystems. Library crates have **zero** `std::env::var`,
     `OnceLock`/`LazyLock`, or `static` mutable/atomic state.
   - **Cohesive Structs (`<= 500` LOC) Over Free-Function Galaxies:** Group state + behavior into
     cohesive structs (`SupervisedProcess`, `WorldManager`, `FileVault`) with methods — never
     6-arg free functions or `*Inputs` parameter bags.
   - **Architectural Port Traits ONLY — Zero Single-Impl Mock Traits:** Define traits **strictly**
     at the canonical `specs/03` Crate & Port Map ports (e.g. `WorldEngine`, `OsppClient`).
     **NEVER** invent single-impl mock-only traits
     (`MonotonicClock`, `HandoverClock`, `HostLoadProbe`, `FakeClock`) when a plain value struct
     (`Duration`, `StopBudget`) suffices.
   - **Extend Canonical Modules Instead of Leaking Internals:** `Forkfile` parsing and secret-taint
     rules stay in the `Forkfile` compiler; `Dockerfile`/OCI parsing stays in the native image
     engine; Btrfs ioctls stay in the world engine; `.localhost` routing and HTTP framing stay in
     the ingress; `OSPP v1` frames stay in the wire/OSPP module. Add predicate/visitor helpers
     inside the owner module — never re-scan `$` tokens, headers, or argv downstream.
   - **Think Upwards:** If a cross-backend DI conflict prevents a clean non-leaky tree, **STOP** and
     escalate `STATUS: blocked` (`BLOCK_KIND: direction-challenge`) rather than hacking around it.
     The lead turns it into a `kind:human` issue that blocks only that slice; other work continues.

2. **Lab-First E2E Testing & Coverage Economy — Zero Mocks (`review-tests`):**
   - Test with real disk directories (`~/.cache/slipfork`, `.slipfork/`, `/var/tmp`, or disk
     `tempfile` — never heavy state on RAM `/tmp`), real `git`/shell subprocesses, real Btrfs
     subvolumes and `crun` pods, and (for OSPP) the minimal `127.0.0.1:0` loopback reference
     server. **NEVER** write `Mock*`, `Fake*`, `Recording*`, `Stub*`, in-memory vault
     shims, or `chmod 0o555` `TestTreeDriver` theater.
   - Consolidate slow daemon/world boots into 1 rich, cohesive E2E lifecycle journey (reaping
     worlds and `-pgid` process groups cleanly). Write unit tests strictly for subtle pure
     algorithms (DAG cycles/waves, Merkle hashing, `Forkfile` secret taint). Delete 0%-covered
     fallback dead code instead of testing it.
   - Protected critical tests (`crates/*/tests/critical_*.rs` and `**/tests/critical/**`) are
     guarded by `tools/critical_guard.py`; never weaken or delete them unless authorized in your
     node's `paths`.

3. **High-Craft CLI & Scannable Visual Docs (`review-ux`):**
   - Compute dynamic visible column widths (`.max()`, stripping ANSI when measuring) — never shear
     long IDs with hardcoded `{:<16}`/`{:<24}`. Style primary URLs bold/cyan, `running` green,
     `failed` red, and 12-char digests dimmed; emit **zero** `\x1b[` under `NO_COLOR` / non-TTY or
     `--json`.
   - Never swallow slow (`> 200ms`) child progress in blocking `.output()`, silent `sleep` loops,
     or `pull -q`: `spawn()` and stream live lines with `[step/total]` phase headers, spinners, and
     elapsed time. Pin `GIT_AUTHOR_*`/`GIT_COMMITTER_*` on internal git plumbing, format errors as
     `1 line + next:` remedy, lead `doctor` with `✓ Ready` / `✗ N issue(s)`, omit `:80` on port-80
     URLs, warn on stderr when ephemeral (the package enables the user service and the system
     `:80` socket for `SUDO_USER`; headless installs run `docs/install.sh`), and gate
     `[resources]` jargon behind `-v`.
   - Docs & specs: lead with user value + a working copy-pasteable snippet in the first 25 lines,
     use Mermaid diagrams + Zensical `!!!` admonitions + `<= 2`-sentence paragraphs, and ban
     internal `ADR-*` / `M3.*` lawyer prose.

4. **Anti-Vaporware, Upstream Grounding & Pre-`1.0` Scorched-Earth Deletion:**
   - Read `Cargo.toml`, `specs/*`, `TESTING_PLAN.md`, and `vendor/` BEFORE designing or coding.
   - If a required external daemon/webhook/wire spec is missing, **STOP immediately** (zero
     `[derived]`/`[guessed]` markers, zero `Unavailable*` CLI vaporware, zero degraded fallbacks)
     and return a `<= 12`-line `STATUS: blocked` (`BLOCK_KIND: missing-input`).
   - Published `README.md` and `docs/` describe **strictly what runs in the shipped binary**
     (`tools/check_docs_honesty.py`); unshipped UX lives in `specs/` only.
   - Pre-`1.0`: delete superseded commands/types/tests/docs atomically with zero legacy aliases,
     zero `#[deprecated]`, and zero `"Option A vs Option B"` pivot archaeology.

5. **Adaptive Scope, Triad Review Gate & Batched Execution Economy:**
   - **1-Call Discovery & Complete Writes:** Batch initial discovery into **one** command (never
     snoop `.opencode/**` internals, `candidate_meta.json`, `tools/*.py` source, `.gitignore`, or
     `git log`), write complete warning-free files in 1 `write` per file over micro-`edit` loops,
     and write **zero `RESULT.md` essays**.
   - **Coarse Vertical Slices & Triad Gate:** Plan 2–6 cohesive vertical slices per epic (1 writer
     per worktree; serialize shared `cli.rs`/`main.rs`/`Cargo.toml` edits with native blocked-by edges; return
     `STATUS: needs_split` if a leaf explodes across `>= 4` subsystems). `lead` runs the parallel
     **Triad Review Gate**, filters cosmetic nits into at most 1 consolidated fix pass, runs
     targeted crate tests per slice, and leaves the full suites to CI. Tests are budgeted (skill `dispatch`, Lead standard procedure): `tools/test_plan.py plan` names what a diff runs locally, once, and nobody waits on CI.

---

## Repository Safety & Workflow Rules

- **Issues & Scope (skill `issue-tracker`):** All work lives in GitHub issues: milestones +
  `kind:milestone` charters, epics and tasks as native sub-issues, native blocked-by edges,
  `status:*`/`kind:*`/`owner:*`/`area:*` labels. Only `conductor`, `lead`, `planner`, `strategist`
  and `curator` write to issues; workers report to their parent. Touch only the globs in your
  issue's `## Paths` (`tools/critical_guard.py --issue <n>` enforces it for protected tests).
  Out-of-scope findings become `FOLLOWUPS` (new `status:triage` issues), never silent fixes.
- **Autonomy (never stop the loop):** Nobody uses the blocking `question` tool or waits on the
  owner. A `missing-input`, `direction-challenge` or `compat-question` becomes one `kind:human`
  issue (`human:input` / `human:decision`) with options and a recommendation, blocking only the
  issues that depend on it, while everything else continues. Never guess the owner's answer and
  never build around it (Law 4); implementation details inside an accepted spec are yours.
- **Disk, Never `/tmp` `tmpfs`, for Heavy State:** `/tmp` on Linux runners is RAM-backed `tmpfs`.
  Keep worktrees under `.worktrees/`, CoW snapshots/volumes under `~/.cache/slipfork`,
  `.slipfork/`, or `/var/tmp`, and use `/tmp/opencode/` only for tiny short-lived files.
  Build caches are scratch: point one `CARGO_TARGET_DIR` outside the repo/`.worktrees` (e.g.
  `/var/tmp/<branch>-target`), reuse it across verification runs, and `rm -rf` that directory the
  moment the slice is committed. Temporary worktrees are removed with `git worktree remove`,
  never `rm -rf`. Never leave a `target/debug` or `target/release`
  inside a worktree or the repo root — `tools/coverage_report.py`'s fixed `target/cov` is the one
  exception, deleted after the run — and keep per-agent scratch under ~5 GB.
  Delete only your own literal `/var/tmp/<branch>-target` and scratch roots, never a glob and
  never a directory another run may use: a concurrent `cargo test` then loses its binary or cwd
  (ENOENT on spawn, #140); reviewers delete nothing under `/var/tmp`.
- **Python & Rust Execution:** Bare `python`, `python3`, and `pip` are denied. Use
  `uv run --no-project` for `tools/*.py`, `uvx --offline` for linters, and `cargo` for the
  workspace. Coverage runs through `uv run --no-project tools/coverage_report.py` into
  `target/cov`.
- **Confidentiality:** Never mention proprietary client or sibling private repository names in
  code, docs, tests, comments, or commit messages (`Forkfile` and Kerfufoo's public Snow/OSPP
  reference are public specs).
- **Git & PR Workflow (skill `git-workflow`):** One epic (or standalone task/bug) = one
  `<issue>-<slug>` branch in its own `.worktrees/<branch>` worktree from `origin/develop` = one PR
  into `develop` (`Closes #<epic>`), a draft while tasks remain and ready after the epic gate. The
  main checkout (`/home/remy/offworld-nexus/slipfork`) is the **conductor's** working directory,
  not a human's: it stays on `develop`, clean and current, and the conductor never develops in it.
  Leads, workers, planner, curator, reviewers and the other agents never edit, commit, switch or
  pull there; they work only in `.worktrees/<branch>` and the scratch locations. Branch owners
  commit and push with explicit paths
  (`git add -- <explicit files>`): `lead`, `architect`/`strategist`/`curator` on their own branch,
  `conductor` for release PRs or a push a lead was denied. The `conductor` merges green PRs through
  `.opencode/bin/merge-pr` (it refuses drafts, red or pending CI, conflicts and `release/*`).
  Feature PRs add a fragment `changelog.d/<issue>-<slug>.md` and never edit `CHANGELOG.md`;
  `release/<version>` PRs carry only the version bump and the dated `CHANGELOG.md` that
  `tools/changelog_release.py` assembles from the fragments. The owner merges
  them and tags `v<version>` (publishing is tag-driven). Never push to `develop`, force-push, tag,
  or run `gh pr merge` directly. The owner is the human who reviews and merges releases through
  GitHub; they do not use this folder, so nothing is ever "left for the owner" in it.
- **The conductor's checkout (permissions enforce it):** `edit` is allowed only under
  `/home/remy/offworld-nexus/slipfork/.worktrees/**`, the gitignored `.opencode/state/**` and the
  scratch locations (`/tmp/opencode`, the session scratchpad, `/var/tmp`). In that checkout only the
  conductor may run `git switch develop`, `git pull --ff-only`, `git fetch origin --prune --tags`
  and `git restore -- <explicit tracked files>`; `checkout --`, `reset --hard`, `clean`, `stash`,
  `rebase` and `commit --amend` are denied for everyone. Shell writes (`>`, `sed -i`, `cargo`
  output) are not covered by `edit` rules, so a lead's brief must pass **absolute worktree paths**
  to its workers, and before reporting the lead runs
  `git -C /home/remy/offworld-nexus/slipfork status --short`, which must print **nothing**; any
  line means an agent wrote outside its worktree: revert it (or ask the conductor to) and report it.
- **Lab VM gate (`tools/do_vm.py`):** `sync`, `test`, `suite`, `ssh`, `reap` and `run-synced` take the exclusive lab VM gate (`/var/tmp/slipfork-vm-gate.lock`, overridable with `SLIPFORK_VM_GATE_LOCK`) themselves, so no wrapper `flock` is needed; an explicit `flock` on that same file around `tools/do_vm.py` is optional and safe. Live suites run as `tools/do_vm.py suite [--repeat N] [--cold-store] -- <cargo test args>` (one sync, one hold, `cargo test` as the `slipfork` suite user); `--cold-store` also reaps leaked daemons and resets the cold image store before each run (needed by `slipfork/critical_status_live`). `run-synced -- <command>` is only the root-envelope escape hatch (one sync and one command as root under one hold). `sync` restarts `slipfork.service`, so run one sync per hold and never hold the gate idle.
- **Shell Discipline (permissions are checked per command):** A `Permission denied: shell` error
  names one denied subcommand, never "the shell": split the call and retry the parts separately,
  then report the exact denied command. Run each `git commit`, `git push`, `gh pr ...` and
  `merge-pr` as its own call; write commit messages and PR/issue bodies with the file-write tool
  into `.opencode/state/` (gitignored) or `/tmp/opencode/`, never a `cat <<EOF` heredoc (the
  matcher can read a denied command named inside the body as a command to run), and pass
  `-F <file>` / `--body-file`; use literal paths in `rm`, `git -C` and `cd`. Never work
  around a denied command by another route (API calls, other tools): report it. After any
  permission edit, `uv run --no-project .opencode/bin/check-permissions.py` must pass.
  - **Test logs (never filter `cargo test`):** run the workspace suite as
    `cargo test --workspace --no-fail-fast`, logged to the path skill `dispatch` gives (Lead standard procedure, item 5), then grep the **saved** log. Never pipe `cargo test` through `grep`,
    `tail` or `head`: a filter drops the panic text and the test name. `--no-fail-fast` is always
    on, so one failing crate cannot hide the others. A host-resource verdict is an environment fault, not a flaky test (dispatch item 5). On any failure, paste the test name, panic
    text and `cut -d' ' -f1-3 /proc/loadavg` into the flake issue; keep the log until the PR
    merges, then delete it.
  - A worktree that still holds its own `target/` (a stray build) goes away with
    `git worktree remove`, never `rm -rf`.
  - Before pushing a changed message, string or other wording, grep **all** tests, including the
    live-only `critical_*` pins that run only in CI's `live` job.

## Where Things Are

| Path | What |
|---|---|
| `specs/` | Clean-sheet specification suite: `01-forkfile.md`, `02-cli-ux.md`, `03-under-the-hood.md`, and the testing/packaging specs. |
| `TESTING_PLAN.md` | Root user-story E2E testing contract (fail-closed boundaries, lab journeys, coverage economy). |
| `.opencode/LESSONS.md` | Concise host, Rust, Linux namespace/process-group, Btrfs subvolume, AppArmor, and OpenCode facts. |
| `.opencode/` | Agent harness: `agents/`, `skills/`, `commands/`, the autopilot plugin, `bin/merge-pr` and `bin/check-permissions.py`; local state in gitignored `.opencode/state/`. Work items live in GitHub issues (the old `plan/` tree is in git history only). |
| `crates/` | Rust workspace: `slipfork` CLI/daemon, `Forkfile` compiler, world/Btrfs engine, native image engine, ingress, OSPP, and VCS crates. |
| `@slipfork/opencode` | OpenCode V2 plugin (`ctx.worktree.transform` + `ctx.shell.hook` + `ctx.session.hook`). |
| `scripts/` | Release scripts: `build-bundle`, `build-deb`, `build-rpm`, `build-arch`, `build-apk`, `build-lsp`, `build-standalone`, `check-bundle-layout.sh`, `check-install.sh`, `check-portable-elf.sh`, `release_stamp.py`. |
| `docs/install.sh` | Universal installer entry point (`curl … | sh`) for every distro. |
| `packaging/` | Distro recipes, systemd units and `stage-dist.py` (validates the `offworld-dist` bundle) consumed by `scripts/`; never a second installer implementation. |
| `tools/` | Stdlib-only harness: `guard.py`, `critical_guard.py`, `check_docs_honesty.py`, `coverage_report.py`, `do_vm.py`. |

## Skills Index (load with `skill`)

| Skill | Load when |
|---|---|
| `dx-first` | Designing CLI/`Forkfile` UX, writing `specs/**`, `README.md`, or running `review-ux` |
| `engineering-laws` | Designing, coding, planning, or reviewing anything (Five Non-Negotiable Laws & Triad Gate) |
| `issue-tracker` | Reading or changing any GitHub issue, label, milestone or owner question (`gh`) |
| `dispatch` | Spawning subagents, running the Triad Review Gate, triaging findings, or escalating |
| `rust-standards` | Writing or reviewing Rust crates (`crates/*`) |
| `testing` | Writing consolidated lab E2E / protected critical tests or running `review-tests` |
| `git-workflow` | Branches/worktrees per epic, staging explicit files, slice vs epic-gate checks, committing, PRs and release PRs |
