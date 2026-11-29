---
id: M3.212
title: "Moved checkout: ps lies (stopped while running), duplicate world rows, bare clap error for shell"
kind: task
status: active
owner: implementer
priority: 3
depends_on: []
paths:
  - "crates/slipfork/src/daemon/**"
  - "crates/slipfork/src/status/**"
  - "crates/slipfork/src/world/**"
  - "crates/slipfork/src/cli/**"
  - crates/slipfork/src/compose.rs
  - "crates/slipfork-world/src/ledger/**"
  - crates/slipfork/tests/critical_status_live.rs
  - crates/slipfork/tests/critical_fork_live.rs
  - crates/slipfork/tests/critical_cli_surface.rs
  - crates/slipfork/tests/critical_daemon.rs
attempts: 1
max_attempts: 3
escalation: none
created: "2026-11-29T18:20"
updated: "2026-11-29T18:39"
---

# Owner repro (branch `release/0.2.0`, 0.2.0 binary)

The repo was moved from `/home/remy/offworld-nexus/slipfork` (ext4, data-home store) to `/home/remy/slproj/slipfork` (Btrfs). Then:

```
$ slipfork up
→ [1/2] image  docs  running … ✓ Ready -> http://slipfork.localhost

$ slipfork ps
○ slipfork  ~/slproj/slipfork  stopped          # <-- the world is RUNNING

$ slipfork status
● test1     ~/slproj/test1
✗ slipfork  ~/offworld-nexus/slipfork
! checkout `/home/remy/offworld-nexus/slipfork` is missing — restore it or run `slipfork down slipfork`
○ slipfork  ~/slproj/slipfork          stopped  # <-- same name, second row, wrong state
```

Also:

```
$ slipfork shell
error: the following required arguments were not provided:
next: run `slipfork --help` to see the available surface.
```

# Bugs

1. **`ps`/`status` trust a ledger row instead of the live world.** After the move, the row for the new path says `stopped` while the daemon is serving it (`up` says Ready, the URL works). `ps` must reflect the daemon's actual running world (lease/live pid), not a stale row state.
2. **A moved checkout creates two identities with one name.** The old row (`offworld-nexus` path, now missing) is reported as a broken world with a remedy, and the new path is a second row with the same world name and the wrong state. `up` in the moved checkout should **adopt** the existing world (same name) when the old checkout is gone, or fail closed with a clear, actionable message; it must never leave two entries for one running world.
3. **`slipfork shell` without a target prints an empty clap error.** It must name the required argument and give one `next:` (`slipfork shell <service|resource>`), like every other refusal.

# Fix

- One owner for "world state": derive `ps`/`status` liveness from the daemon (`Lease` + live pid/socket), falling back to the ledger only for worlds the daemon does not know; a running world can never render `○ stopped`.
- Moving: on `up`/`ensure_chain`, if a row with the same world name exists under a different `checkout_path` and that old path is gone, adopt it (update the path, keep the lease/world data) and log it once; if the old path still exists, refuse with one `next:`.
- Converge stale `checkout missing` rows so `status` shows a single entry per world after adoption (delete or mark `broken`, with the working remedy that actually clears it).
- `shell` gets a proper `Failure` with the missing argument named.

# Acceptance

- Live repro on the droplet (two Btrfs mounts/paths): boot from path A, move/recreate the checkout at path B with the same directory name, `up` at B → `ps` shows the world **running** once, `status` shows one entry, no `checkout missing` duplicate; the URL serves.
- `slipfork shell` with no args → one line naming `<target>` + one `next:`.
- `make check`; Triad (arch/tests/ux); commit `[M3.212] ...` on `release/0.2.0`, done, no push.
