---
id: M3.236
title: "M3.233 gate follow-ups: env concurrency, LOC splits, weak tests, stale-daemon UX, pnpm audit"
kind: task
status: done
owner: implementer
priority: 3
depends_on: []
paths:
  - "crates/slipfork-world/src/engine.rs"
  - "crates/slipfork-world/src/engine/**"
  - "crates/slipfork-world/src/boot/stamp.rs"
  - "crates/slipfork-world/tests/world_env_live.rs"
  - "crates/slipfork-forkfile/src/boot.rs"
  - "crates/slipfork-forkfile/src/boot/**"
  - crates/slipfork/src/daemon/mod.rs
  - "crates/slipfork/src/daemon/lifecycle/up/**"
  - crates/slipfork/src/daemon/identity.rs
  - crates/slipfork/src/daemon/boot.rs
  - crates/slipfork/src/daemon/lease.rs
  - "crates/slipfork/src/daemon/lease/**"
  - "crates/slipfork/src/world/runtime/**"
  - crates/slipfork/src/world/up.rs
  - "crates/slipfork/src/daemon/lifecycle/logs/**"
  - crates/slipfork/src/ui/report/failure.rs
  - crates/slipfork/tests/critical_cli_surface.rs
  - crates/slipfork/tests/critical_status_live.rs
  - crates/slipfork/tests/critical_world_journey.rs
  - crates/slipfork/tests/critical_fork_live.rs
  - crates/slipfork/tests/critical_forkfile.rs
  - docs/cli.md
  - "docs/agents-and-opencode.md"
  - "specs/02-cli-ux.md"
  - README.md
attempts: 1
max_attempts: 3
escalation: none
created: "2026-12-03T02:39"
updated: "2026-12-03T16:23"
---

# Owner

Follow-up from the M3.233 Triad gate (45aead7 + e08cc47). Everything below is non-blocking; the gate's blockers were fixed in the M3.233 commit that follows e08cc47.

# Findings to fix

## Concurrency and lifecycle (slipfork-world)
- `ensure_env` (engine.rs, check-then-create): nodes of one image run in parallel (`boot/schedule.rs` `spawn_blocking`), and each pod bind calls `ensure_env`. On a first boot, two unordered nodes can both see the env missing; the loser's `create_subvolume` fails with EEXIST and `btrfs/ioctls.rs` does not tolerate it, so that step fails. Fix: on a create error, re-check `is_subvolume_path` and accept it, or serialize per `(world, image)` with a lock field on `BtrfsEngine` (not a static).
- Fork and env probes: `is_subvolume_path(...).unwrap_or(false)` (engine.rs ~353, ~366) drops an env silently on a probe error; propagate with `?` so the fork rolls back.
- `ensure_env` replacing a plain-file leftover (crash mid-create) has no test.
- `world_env_live.rs`: a failing assertion before cleanup leaks Btrfs subvolumes under `SLIPFORK_TEST_ROOT`; use a drop guard that deletes subvolumes via the engine.

## File size and cohesion (LAW 1, 500 LOC)
- `crates/slipfork-world/src/engine.rs` (~551 LOC): move env code into `engine/envs.rs` (pattern: `engine/teardown.rs`).
- `crates/slipfork-forkfile/src/boot.rs` (~534 LOC): move `UV_POD_ENV`, `UV_PROJECT_VENV`, `uv_interpreter_mismatch`, `strip_ansi` into `boot/uv.rs`.
- `crates/slipfork/src/daemon/lifecycle/up/mod.rs` (~632 LOC): move `is_idle`, `HOST_BOOT_STEM`, `boot_log_dir` into `up/idle.rs` and `up/boot_log.rs`.
- `is_idle(bool, bool, bool, bool)` is a positional-bool bag: replace with an `IdleGate` struct and method.
- `strip_ansi` is hand-rolled; use `console::strip_ansi_codes` if the forkfile crate may take the dependency.

## Tests that do not prove what they claim
- `boot_log_never_lands_in_the_checkout` (up/mod.rs) never runs `up`; its checkout assertions are vacuous. Drive the real boot-log path with a seeded `.slipfork/supervisor.log` and assert removal and no `host.boot.log` in the checkout.
- The stale `supervisor.log` removal has no seeded test; `critical_status_live.rs` passes even if removal never runs.
- `env_stale_stamps` (runtime/pods.rs) and `StampStore::distrust` (slipfork-world stamp.rs) have no test: a matching uv stamp over a broken env must stop being trusted.
- `boot/tests.rs` asserts `pod_env == UV_POD_ENV` (tautology). Assert the literal pairs: `UV_PYTHON_DOWNLOADS=never`, `UV_PYTHON_PREFERENCE=only-system`, `UV_PROJECT_ENVIRONMENT=/opt/slipfork/venv`.
- `critical_world_journey.rs`: no venv assertion. After `up`, assert `<store>/envs/<world>/<image>/bin/python` exists and extend the inode check to the checkout `.venv`.
- `setup_envs_ready` (up/plan.rs) and its `serving.rs` caller: no test that a deleted env under a matching head returns false.
- `lease.rs` head test covers only `uv.lock`; add a `pyproject.toml` edit that must move the head.
- `steps/tests.rs`: add the transcript where a hint block is followed by an unindented `error:` mismatch.

## UX and docs
- Stale-daemon remedy (`daemon/identity.rs` ~166): first line should say to run `slipfork down` if worlds are up, with `kill <pid>` as fallback, because killing the daemon orphans live worlds. Also scope the no-pid `pkill -f 'slipfork __daemon'` to the current user (`pkill -u "$USER" -f ...`).
- Shebang missing-interpreter remedy (`helpers.rs` `resolve_wrapper`) hardcodes `FROM python:3.14-slim`; derive the example or say "the image that built the venv".
- Generic uv failure branch (`steps.rs`, `for line in tail`) still appends raw `hint:` rows to the error body; filter them or document the transcript tail.
- Stale `supervisor.log` strings: `daemon/boot.rs:31` comment and `log_tail` doc, `ui/report/failure.rs:288` and its test at `:291` now point at a file `up` deletes; point them at `host.boot.log`.
- Sample output still shows `python:3.13-slim`: `docs/cli.md:115`, `specs/02-cli-ux.md:168` and `:221`; update to `python:3.14-slim`.
- `README.md:76`: "`.venv` ... fork" omits the world-owned `envs/` venv; mention it as `docs/agents-and-opencode.md` does.
- `slipfork logs` treats every `*.log` in the world dir as a capture id, so `host.boot` appears there (previously `boot`).

## Flakes
- `crates/slipfork/tests/critical_cli_surface.rs:556` (`lifecycle_verbs_take_a_positional_target_and_refuse_unknown_names`) fails under `make check` load and passes alone (9/9 on two solo reruns). Failing assertion text: `error: the slipfork daemon did not answer at \`/var/tmp/slipfork-cli-target-…/run/daemon.sock\`: No such file or directory (os error 2)` from `run_isolated(["up", "ghost"])`; the daemon socket is not yet bound when the CLI connects. Fix: wait for the socket with a bounded retry in the test helper, or make the CLI's startup wait for the socket before connecting. Not caused by M3.233; observed in the `make check` run for 66767c2.

- `crates/slipfork/tests/critical_fork_live.rs:982` (`fork_and_drop_a_live_world_without_leaving_snapshots`): the 8-component fork median is over the 8.0s bound on the shared droplet at BOTH the pre-M3.233 baseline `d228c6f` (samples 9.33s, 9.83s, 9.86s, median 9.83s) and the M3.233 tree (6.07s, 6.86s, 7.18s, median 6.86s). Pre-existing, droplet load; not a regression. Fix: measure on a quiet droplet or relax the bound with the GitHub-runner headroom documented.
- Earlier `critical_fork_live` reds (`:1380` rollback, `:2107` ancestry) reproduced only with leaked lab daemons (`__daemon`, `__supervise`, world-init, granian, slirp) from other labs left running on the shared droplet. After killing them they passed on the M3.233 tree. Fix: the suite should refuse to start while lab-scoped daemons exist, or reap them itself.

## Audit (deferred from M3.233 design item 7)
- `@pnpm`, `@npm`, `@yarn`, `@bun` have the same host/pod `node_modules` clash. Decided and implemented in M3.239 (world-owned `node_modules` overmount, reality-checked setup). Not in this node.

Stale-daemon handover is tracked in M3.235, not here.

# Acceptance

- Each item above is either fixed with a test that fails before and passes after, or explicitly deferred with a reason in the node's LOG.
- The files named above are each under 500 LOC after the moves.
- `make check` exits 0; `tools/check_docs_honesty.py` exits 0.
- A live `up` with two parallel setup nodes of one image completes without EEXIST (the ensure_env race).
- The pnpm/npm/yarn/bun item is closed by pointing at M3.239 (no audit here).
