---
id: M3.244
title: "Packages: darwin/aarch64 LSP archive on macos-26 is cancelled at 15m on a third of runs"
kind: task
status: done
owner: implementer
priority: 3
depends_on: []
paths: [.github/workflows/packages.yml]
attempts: 1
max_attempts: 3
escalation: none
created: "2026-12-03T20:21"
updated: "2026-12-03T20:23"
---

# Problem

`Packages` › `slipfork-lsp archive (darwin/aarch64)` was cancelled after exactly 15m on three runs today (013:52, 15:52 and 16:22 starts; runs 47120249280, 47143707161, plus the 98cb677 run), each time green on rerun or on the next commit. It runs on `macos-26` (`.github/workflows/packages.yml` ~334, chosen "so one starved arm64 pool cannot block release artifacts"), while CI's darwin/aarch64 job on `macos-15` never hung. A job that never gets a runner is cancelled, and a release build would need a manual rerun.

# Fix

- Find out from the cancelled jobs' logs/annotations whether a runner was ever assigned (queue starvation vs a hang inside a step). Use `gh run view --log` / job annotations; record the evidence.
- If it's `macos-26` pool starvation: build the archive on the runner CI already proves (`macos-15`, arm64) or `macos-latest`, and update the comment. If it's a hang in a step: put a `timeout-minutes` on that step and fix the hang.
- No `continue-on-error`, no skipping the leg: the darwin/aarch64 LSP archive is a release artifact.

# Acceptance

- Evidence recorded; the leg builds on a pool with no cancellations across 3 consecutive pushed runs (or a real step fix proven on a run).
- Commit `[M3.244] ...` with `.github/workflows/packages.yml` only; done; no push.
