#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""DigitalOcean dev-VM harness: Btrfs volume, Docker-free/Rust, `:80` socket activation.

Boots one disposable Ubuntu 24.04 droplet, attaches a 100 GiB block-storage volume formatted
**Btrfs** at `/var/lib/slipfork` (`user_subvol_rm_allowed,noatime`), provisions `btrfs-progs`,
AppArmor, and a Rust toolchain (no Docker), links the account's `~/.cache` onto that
volume, syncs the working tree, builds the product binaries (named by `cargo metadata`) and
installs them into `/usr/local/bin`, and runs `slipfork daemon install` (per-user unit) plus
`slipfork daemon install --ingress` so `slipfork-ingress.socket`
owns `:80` (the `userns` AppArmor profile and the control-socket handover are rendered by that
product command only; this harness never writes either). `sync` also refreshes the stamped
`/home/slipfork/demo` checkout from the tracked `support/demo` template and commits the result
(`sync <short-rev>`) whenever the tree carries it.
No host `crun` is installed: the pinned static binary ships inside the `L0` world rootfs.

`up` is idempotent by the tag `slipfork-dev-vm` and never reformats a device that carries a
filesystem. A volume this invocation creates is formatted Btrfs; a pre-existing blank volume is
only formatted when the operator passes `--format-blank`, and only after the first 8 MiB read
back as all zeros (a filesystem can keep label copies at 0..4 MiB). A detected foreign
filesystem always fails closed, even with `--format-blank`. When the tagged droplet exists but
the harness identity cannot open it, `up` detaches the volume, destroys the droplet, and
recreates it on the same volume. `down --yes` is the only command that deletes the volume; it
keeps it unless `--delete-volume` is given.

  tools/do_vm.py up      [--region ams3] [--size s-4vcpu-8gb] [--volume-gb 100]
                         [--identity PATH ...] [--authorized-key PATH ...]
                         [--format-blank] [--yes]
  tools/do_vm.py status  [--identity PATH ...]
  tools/do_vm.py sync
  tools/do_vm.py test    [--identity PATH ...]
  tools/do_vm.py suite   [--identity PATH ...] [--repeat N] -- <cargo test args> ...
  tools/do_vm.py ssh     [--identity PATH ...] [-- <remote command> ...]
  tools/do_vm.py run-synced [--identity PATH ...] -- <command> ...
  tools/do_vm.py down    [--yes] [--delete-volume]
  tools/do_vm.py reap    [--older-than HOURS] [--max N] [--apply] [--identity PATH ...]

`reap` removes leaked live-suite scratch (`<prefix>-<pid>-<nanos>` run roots, and the pre-#182
`<prefix><pid>-<hex8>` names) from the lab volume `/var/lib/slipfork`. It is a **dry run unless
`--apply` is given**, and it prints the table either way. Always read the dry-run table before
`--apply`. An entry is removed only when every rule holds: its whole name matches a pattern in
`tools/do_vm/scratch_names.py`; its own mtime is older than `--older-than` hours (default 12); it is
owned by the `slipfork` user; it is a real directory (a symlink is reported and never followed); no
mount point and no mount under it; and no process has it open or as its cwd or root. At most `--max`
entries (default 50) are removed per run, oldest first. The store `.slipfork-store`, the ready marker,
`.live` and `home-slipfork` are never touched, and `/mnt` loop mounts are only reported, never unmounted.

The lab VM gate is an exclusive `flock` on `/var/tmp/slipfork-vm-gate.lock` (`SLIPFORK_VM_GATE_LOCK` overrides the path). `sync`, `test`, `suite`, `ssh`, `reap` and `run-synced` hold it for their whole run, while `up`, `down` and `status` do not; `SLIPFORK_VM_GATE_HELD=1` says the caller already holds it, and `SLIPFORK_VM_GATE_TIMEOUT` (seconds, default 3600) bounds the wait.

The lab VM budget is 45 gate minutes per branch (`tools/do_vm/budget.py`, ledger in `/var/tmp/slipfork-vm-budget/`). A spent branch is refused `suite` and `run-synced`: CI's `live` job proves the rest. `SLIPFORK_VM_BUDGET_MINUTES` grants more; `develop` and a detached HEAD are not limited.

`suite -- <cargo test args>` is how a lead runs live suites on the VM. It takes the gate once, runs one `sync`, then runs `cargo test <args>` as the `slipfork` suite user, in the same environment `test` uses, and reaps lab daemons at the end. `--repeat N` (1 to 10, default 1) runs the same command N times in that one hold: a failed run does not stop the next, the exit is the first failing run's, and a repeated run ends with `N runs: P passed, F failed`. Each run streams live under a `[step/total]` header.

`run-synced -- <command>` takes the gate once, runs one `sync`, then runs the command on the VM as **root**, in the owner envelope, under that same hold. It is the escape hatch for owner-envelope commands; live suites use `suite`, not `run-synced`, because they must run as the suite user. `sync` restarts `slipfork.service`: one sync per hold, and never hold the gate idle.

`sync` is also the install step: it refreshes `support/demo` at `/home/slipfork/demo` from the
tracked template and commits `sync <short-rev>` on every run (a tree without that template skips
the seed), builds the
product binaries (their names come from `cargo metadata`, in the `debug` profile), installs them
into `/usr/local/bin`, runs `slipfork daemon install` as the suite user and
`slipfork daemon install --ingress` as root (with `SUDO_UID` naming the suite user) — the single
writer of the units — then enables both units and asserts
`systemctl is-active slipfork-ingress.socket` and `systemctl --user is-active slipfork`.
Both `sync` and `test` therefore stop the installed units and hand the control socket over from
any running `slipfork daemon`, so every running world's processes stop until the next `slipfork up`. A
missing binary fails closed naming `tools/do_vm.py test`.

Design notes: `specs/03-under-the-hood.md`. This is a test harness, never a supported
deployment path.
"""

from do_vm.cli import main


if __name__ == "__main__":
    raise SystemExit(main())
