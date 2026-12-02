---
id: M3.232
title: "Packages: opensuse/tumbleweed leg can't refresh repo-oss, crun missing"
kind: task
status: done
owner: implementer
priority: 3
depends_on: []
paths: [.github/workflows/packages.yml, "scripts/**", "packaging/**"]
attempts: 0
max_attempts: 3
escalation: none
created: "2026-12-03T00:07"
updated: "2026-12-03T00:11"
---

# Problem

PR #9 Packages leg `opensuse/tumbleweed installs and runs it (amd64)` has failed on every run since 2026-11-29 (runs 46307062335, 46961416831, 46990386953): `[repo-oss|http://download.opensuse.org/tumbleweed/repo/oss/] Failed to retrieve new repository metadata`, the repo is skipped, then `nothing provides 'crun'`. Consistent across days, so not a transient mirror blip.

# Fix

Reproduce in an `opensuse/tumbleweed` container (podman, or a GitHub Actions run via `workflow_dispatch` if no local runtime) and find the real cause: http vs https redirect, the container's preconfigured repo URL, a stale `zypper`/libzypp vs new metadata format, or signature/key changes. Fix the install recipe in `.github/workflows/packages.yml` (e.g. switch the repo to https `cdn.opensuse.org`, `zypper --gpg-auto-import-keys refresh` with a bounded retry that fails loudly, or update `zypper`/`libzypp` first). No `|| true`, and never skip the leg.

# Acceptance

- The tumbleweed leg installs `crun` and the `.rpm`, and `slipfork` runs, on a real GitHub Actions run of this branch.
- Commit `[M3.232] ...` with explicit paths; done; no push (the conductor pushes).
