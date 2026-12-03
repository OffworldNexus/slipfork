---
id: M3.239
title: "Node prequels: pods get a world-owned node_modules mounted over the checkout's"
kind: task
status: done
owner: implementer
priority: 3
depends_on: [M3.236]
paths:
  - "crates/slipfork/src/world/**"
  - "crates/slipfork-world/src/**"
  - "crates/slipfork-forkfile/src/**"
  - "crates/slipfork/src/boot/**"
  - "crates/slipfork/tests/**"
  - "crates/slipfork-world/tests/**"
  - Makefile
  - .github/workflows/ci.yml
  - "specs/01-forkfile.md"
  - "specs/03-under-the-hood.md"
  - "docs/**"
  - tools/do_vm.py
  - "tools/do_vm/**"
  - "tools/tests/**"
  - crates/slipfork/src/daemon/lifecycle/up/plan.rs
  - Cargo.lock
  - "crates/slipfork-forkfile/Cargo.toml"
attempts: 1
max_attempts: 5
escalation: none
created: "2026-12-03T12:56"
updated: "2026-12-03T20:20"
---

# Problem

Same class as M3.233's `.venv` bug, for Node: in a dev world the checkout is bind-mounted, so a pod's `pnpm install` / `npm ci` / `yarn` / `bun install` writes the HOST's `node_modules` (and vice versa). Native addons get built for the pod's libc and break the host's tooling, the host's `node_modules` gets replaced, and installs fight. M3.236 only asked for an audit; this node is the fix.

# Design (conductor decision)

- Per world, per (image, lockfile dir), one world-owned Btrfs subvolume `<world>/envs/<image>.node[.<lockdir>]` (the M1 deviation in LOG: `.node`, not `-node`, because image ids may hold `-`; `/` in a lockdir becomes `.`, `.` becomes `%2e`, `%` becomes `%25`), owned by the world engine like `envs/<image>`. In every dev-world pod of that image (setup, services, hooks, exec, one-off), it is bind-mounted **over** `<workdir>/<lockdir>/node_modules`, at the same path. Pods see their own `node_modules`; the host's directory underneath is never read or written by pods. Paths stay identical, so Node resolution, `node_modules/.bin/<bin>` and the `@pnpm exec <bin>` direct-bin launch need no rewriting.
- If the host has no `node_modules` dir, create the empty mount point as the invoking user (uid mapping) so the overmount has a target; never create anything else in the checkout.
- Package-manager caches/stores go to a store-level cache (e.g. `PNPM_STORE_DIR`, `npm_config_cache`, `YARN_CACHE_FOLDER`, `BUN_INSTALL_CACHE_DIR`), so reinstalls stay fast and nothing lands in the pod's ephemeral `$HOME`. Hardlinks across mounts fail, so set the copy/clone import method explicitly; no silent fallback warnings.
- The setup node is reality-checked like `@uv`: key covers image head + lockfile + package.json, AND it re-runs when the subvolume is missing/empty or the manager's marker (`node_modules/.modules.yaml`, `.package-lock.json`, `.yarn-state.yml`, bun's lock state) is absent.
- Fork CoW-clones these subvolumes with the world; `drop` deletes them with the world (as `envs/<image>`); concurrent creators are safe (same EEXIST-recheck as M3.233's `ensure_env`).
- Non-dev worlds don't bind the checkout; no overmount there.
- Specs 01 §7 and 03 (layout, prequels, direct-bin) and docs (tutorial step 3's `@pnpm`, forkfile reference) say: host `pnpm install` is fine; pods have their own `node_modules`; the next `up` syncs pods from the lockfile.

# Acceptance

- Live on the droplet, tutorial step 3 shape: host `pnpm --dir front install` (host `node_modules` exists), `@pnpm exec vite dev …`, `up` → Ready and serves; host `front/node_modules` inode + a sample file's mtime unchanged after `up`; host `pnpm add <pkg>` → next `up` re-syncs the pod env and serves; deleting the pod subvolume → next `up` re-syncs; fork → setup `up to date`, no reinstall.
- A lab test for each, registered in `LIVE_SUITES`; `make check`; full `tools/do_vm.py test` green; Triad once (one fix pass, rest to a follow-up done in the same run); commit `[M3.239] ...`; done; no push.
