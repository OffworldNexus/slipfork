# Changelog

All notable, user-visible changes to Slipfork. The format follows Keep a Changelog, and versions
follow Semantic Versioning while the `# forkfile: 0.1` format is pre-`1.0`.

## [0.2.0] - 2026-12-26

### Added

- `slipfork gc [--dry-run]` deletes the stopped worlds whose checkout is gone that `drop` would accept,
  keeping and listing running worlds and active forks, and clears the image nodes no running world
  uses; `--dry-run` lists both and changes nothing, and `gc` never prompts.
- Service addresses: `web.host`, `web.port`, and `web.url` resolve in runtime `env`, e.g.
  `API_URL = web.url`. The value stays in the same world, and a fork resolves its own copy.
- `slipfork exec -- <cmd>` works with no target: the folder you run it in picks the image whose build
  context holds it. One service is entered, an image without services gets a one-off pod, and several
  services, a tie, or no match refuse with one `next:`.
- `slipfork shell` works with no target the same way: the folder you run it in picks the image, one
  service gets a real PTY, an image without services gets a one-off pod, and several services, a tie,
  or no match refuse with one `next:`. `slipfork shell <target>` is unchanged, and a database or cache
  still needs its name.
- `up` keeps `.slipfork/` and `.forks/` out of `git status`: inside a git work tree it appends
  `/.slipfork/` and `/.forks/` to `.git/info/exclude` once, never touches `.gitignore`, and an
  unwritable exclude file prints one note instead of failing the boot.
- `image <id> { ... }` with no folder now builds `./<id>`; a missing or non-directory `./<id>` is
  refused with `Forkfile:line:col` and a `next:` line. `image api .` and `image api ./backend` are
  unchanged. `up` and `open` errors on an invalid `Forkfile` now show the column and the diagnostic's
  own `next:`.
- `slipfork ps` and `slipfork status` list each postgres `database` as a child row under its resource,
  the name `slipfork shell` takes. `--json` carries `services[].databases`, and a stopped world or fork
  still shows its postgres rows and databases as `stopped`.
- Image-identity `crun` pods: the image's `USER` is mapped 1:1 onto the host uid, the Docker
  capability set is applied, `from`-only builds default to container root, and every step and pod
  runs under `0022`.
- `ForkLedger` convergence (`ConvergeExecutor`) rebuilds a drifted fork towards its parent in
  place, and `ps` reconstructs lineage from the ledger offline.
- `slipfork doctor` adds a `Process limits` row that warns when you are near a task, process or open-file limit. A spawn that runs out of process slots now prints one friendly `error:` line: it names the cgroup and its numbers when that cgroup is at least 95% full, and otherwise says the per-user process limit was reached, with `next: slipfork doctor`.

### Changed

- A store that is not on Btrfs (or whose disk is unmounted) now refuses `up`, `down`, `drop` and `gc`
  with one cause and one `next:` that names the store to mount and the command to retry.
- A masked secret (`[REDACTED]` in `secret list` and `env`) now has its own violet colour instead of
  dim yellow, so it no longer reads as a warning; a value shown with `--reveal` stays plain bold.
- Project verbs find the project like `git` finds `.git`: from a subfolder such as `notes/api`,
  `up`, `down`, `ps`, `exec`, `logs`, `env`, `open`, `secret`, `fork`, `drop`, and `docker build`
  use the nearest ancestor `Forkfile`. A `Forkfile` in the current folder still wins, and outside
  every project the error names the folders searched.
- A verb run with no world up says `no world is running in this project` instead of `... in this
  directory`, since the project root, not the folder you stand in, picks the world.
- The cache resource is Valkey. `valkey <id>` replaces `redis <id>` with the same `.url`, `.host`,
  and `.port` properties and an optional `version` that defaults to `9`. The pod runs
  `valkey-server` from the `valkey/valkey` image, and `exec`, `shell`, `ps`, `status`, and `logs`
  say Valkey.
- The URL scheme stays `redis://`, the RESP wire protocol every client speaks.
- Secondary notes, such as the upgraded-daemon notice and the `○` of a disabled feature, use one
  grey instead of the faint style that many terminals draw as plain text. Output is unchanged
  under `NO_COLOR`, off a TTY, and with `--json`.
- When the daemon owns running worlds, upgrading no longer refuses connections: the new daemon takes
  over the front door first, so requests queue instead of failing.
- `slipfork doctor` reads the machine's mount table. Storage still judges the folder you run it
  in, but a `Btrfs mounts:` line lists the Btrfs mounts a project could use (container, overlay,
  read-only and `/snap` mounts skipped), the remedy names one to `cd` into, and `--json` gains
  `cwd_ok` and `btrfs_mounts`. Storage no longer passes just because the state directory is on Btrfs.
- `ps` now names `slipfork gc` beside `slipfork drop` in the `checkout missing` remedy.
- Refusals that say the project is not on Btrfs (`up`, `fork`, `drop`, and a supervised boot) now give
  `slipfork doctor`'s remedy: `cd` into a Btrfs mount it lists, or mount a workspace image when none is listed.
- One snapshot graph (`SnapshotStore` + `WorldHeads`) with `Lease` idling, daemon-owned image
  build/pull, and `up --no-cache` to rebuild every step from `FROM`.
- Typed `Report` layer (`Report`/`Row`/`Outcome`/`Failure`): append-only boot output, one failure
  surface with real diagnoses, and `logs --last N` / `-f`.
- Children emit colour hints that the viewer strips before rendering; progress lines use local
  clocks; `fmt` normalises blank lines.
- JS workspaces (pnpm, npm, yarn, bun) run in a dev world instead of being refused: each package keeps its own `node_modules` in the world, and pods never read or write the host's. A glob that matches no package, a package outside the lockfile directory, a nested workspace or a symlinked package still fails with one line and a `next:` remedy (#246).
- Every out-of-process-slots failure prints the same friendly `error:` line with `next: slipfork doctor`, also for `run-once` setup and hook pods, `exec`, PTY `shell`, one-off `exec` pods and image builds. The raw OS error moves to the `-v` `runtime:` row.
- `slipfork up` now gives a service 30 s (was 10 s) to open its port, so a cold or loaded machine no longer fails a healthy uvicorn or vite boot; a service that exits is still reported at once, and a service that never binds now fails with `never opened :PORT within 30s (waited N.Ns)` (#290).
- A world boot that runs out of process slots shows the raw OS error on the `-v` `runtime:` row, like every other out-of-process-slots failure. Without `-v` and under `--json` nothing changes.

### Fixed

- `slipfork status` prints the `next:` remedy of a `!` Forkfile refusal as an indented row directly
  under that `!` row, instead of flush-left.
- `drop` and `gc` mark a fork `deleting` before they destroy its first snapshot, so a crash mid-delete leaves a grey `deleting` row that `up` and `fork` refuse with `next: slipfork drop <fork>` until `drop <fork>` or `gc` finishes it.
- A missing implicit image folder `./<id>` is now refused with the same `Forkfile:line:col` line and `next:` by every verb that reads the `Forkfile` (`ps`, `logs`, `fork`, `features`, reconcile, checkout), not only the first one you run.
- A root-context image with `WORKDIR /app` no longer lets a pod read or write the host's `node_modules` through `/project` or a whole-context `COPY` destination.
- A nested whole-context `COPY` destination inside `WORKDIR` no longer creates a stray `node_modules` directory in the host checkout (#230).
- A `postgres` resource declaring `version 17` (or any other major) now runs that image, and gets its own golden template (`templates/postgres-17`) instead of seeding from one image and adopting the default's `postgres-18` template. Existing default-version templates are kept, not rebuilt.
- `$env.KEY` is quoted for the inner shell in `sudo -u USER sh -c "…"` and `env -u NAME sh -c "…"` scripts, an escaped `\$env.KEY` stays literal text, and `$env.KEY` inside `env -S` is refused at check time with `Forkfile:line:col` and a `next:` line.
- An `env` value that reads a service declared only under an inactive `on` branch (for example `API_URL = worker.url` while `dev` is off) fails at `Forkfile:line:col` with a `next:` line, instead of pointing at a port nothing listens on.
- A `$<declared-symbol>.<prop>` such as `$web.url` in a `run:` or hook command is refused at check time with `Forkfile:line:col` and a `next:` that points to an `env` entry, instead of silently expanding to empty.
- `drop` removes an empty `.forks/` after the last fork is gone, and leaves it while a fork or any
  other entry remains.
- `slipfork ps` inside a fork prints the row as `<fork>--<root>`, the world id, not the bare
  checkout name.
- A dev image built from the project root whose Dockerfile sets `WORKDIR /app` installs its
  `node_modules` into the world, like every other dev image, instead of letting the pod's `pnpm
  install` rewrite your checkout's `node_modules`.
- A dev pod no longer reads or writes your build context's own `.venv` (for example `api/.venv` at
  `/project/.venv`): where the checkout has one, the world's env is bound there instead, so the host's interpreter stays untouched. A checkout without a `.venv` gets nothing created in it.
- `slipfork gc` now says why it kept a world on a store that is not Btrfs, is unreadable, or is unmounted: one cause line and one `next:` under the kept row, and `detail` and `next` on that entry in `--json`. `slipfork fork` on a store that is not Btrfs now names the store, not your checkout.
- `failed-deploy` hooks now run once when a world's boot fails: the original `up` error is still the one reported, and a failing hook adds its own row and `next:` line.
- On the docs site, the copy button of a `console` block copies only the commands: no `$ ` prompt,
  no command output, and a `\` continuation pastes as one command.
- `dev` binds a subfolder build context at its `WORKDIR`: `image api ./api` with `WORKDIR /project`
  shows `api/` at `/project`, so `uv sync` and `pnpm install` find their own manifests.
- A setup step that writes its own lockfile, such as `pnpm install` creating `front/pnpm-lock.yaml`,
  no longer fails the first `slipfork up` with `the checkout changed while the world was booting`:
  the world boots to `✓ Ready`, and the next `up` and `fork` re-run no install. Any other edit to an input the
  head covers still fails closed while the world boots.
- `$env.KEY` in `run:` and hooks reaches the command as one verbatim shell word, including inside a
  nested `sh -c "…"`, with no word-splitting or re-parsing.
- The language server no longer treats an escaped `\$env.KEY` or a `$env.KEY` inside `env -S` as
  an environment reference: go-to and hover skip both, and `env -S` shows the compiler's refusal.
- Build-input digests, `.git` excluded from the build context, unpack mtimes, `arg` symbol
  resolution, daemon build-stamp skew, and store-fallback `ENOENT` handling.
- `slipfork` no longer occasionally fails with "the slipfork daemon exited (exit status: 0) before it answered" when a CLI upgrade replaces an idle daemon on a busy machine: the handover now waits until the old daemon has released its runtime lock before starting the new one (#272).
- A catch-all `route / rewrite <path>` keeps the slash between the destination and the request path: `/api/users` forwards `/v1/api/users`, not `/v1api/users` (#275).
- A `route` path with a trailing slash (`route /old/`) now covers the requests under it in every route mode, so `/old/users` matches it instead of falling through, and `rewrite /v1` forwards `/v1/users` (#275).
- `@bun` installs from the lockfile bun writes: `bun.lock`, bun's text lockfile, or `bun.lockb` where bun is set to write the binary one. A `bun.lock` edit now re-installs the pods' `node_modules` on the next `up` (#303).
- A daemon's convergence no longer deletes the running pods of another daemon that shares the same Btrfs mount: the `<store>/pods` sweep is now scoped to its own worlds, like the runtime pod sweep.
- A fresh `@bun` project no longer needs a lockfile: the first `up` installs and writes `bun.lock`, like `@pnpm`, `@npm` and `@yarn`. (#314).
- The OpenCode plugin install in the docs and the plugin README no longer names `@slipfork/opencode` on npm, which is not published. It installs from a Slipfork checkout with `bun install`, and the config uses the `plugins` key that OpenCode V2 reads.
- `slipfork gc` no longer clears an image node that an `up`, `restart` or `fork` has sealed but not yet leased. While a boot is in flight, `gc` skips the node sweep, names `a boot is in flight` in `nodes_skipped_reason`, and still deletes the gone-checkout worlds; run `slipfork gc` again once the boot ends.

### Removed

- The `redis <id>` keyword has no alias. A `redis` block fails to compile, and its `next:` line
  says to rename it to `valkey`.

## [0.1.1] - 2026-11-24

### Added

- `ADD http(s)://…` in the native Dockerfile builder, fetched and hashed like local build context.
- `make install` / `make uninstall` put a branch build in a user PATH prefix without touching
  packaged binaries.
- `slipfork docker login|logout|list|images|pull|build` — a Docker-shaped surface over the daemon's
  puller and native builder, with no `dockerd` and no socket.
- `arg` expressions can read a running service's `port` (for example `arg PORT = web.port`) when
  that service is declared unconditionally.
- `slipfork logs --last N` tails the last N rendered lines; a followed `-f` implies `20` unless you
  pass one.

### Changed

- Package install now enables and starts the per-user daemon and the system `:80` ingress for the
  installing user (linger, systemd units, AppArmor), so `slipfork daemon install` is gone.
- `slipfork up` never adopts or rewrites your checkout; `fork` copies a plain checkout before
  snapshotting it.
- `up` verifies service health and refuses `✓ Ready` while a service is dead.
- Image builds and boots share one content-addressed snapshot graph (`BuildGraph` + `SnapshotStore`
  with `Lease` heads): an unchanged world is Idle, an edit rebuilds only the affected steps, and
  `up --no-cache` rebuilds every step from `FROM`.
- Worlds and forks are tracked in one SQLite ledger (`state.db`): checkouts are always flat under
  `<root>/.forks/<name>`, `drop` re-parents the children it splices out, and `ps` shows the `←`
  lineage.
- Runtime pods run as the image's resolved `USER` (container root by default) mapped 1:1 onto your
  uid, so tools behave as they would in a container; every step and pod pins `umask 0022`.
- Boot output is append-only scrollback plus one in-place status line (`\r\x1b[2K`) carrying the
  spinner, counter, and clock, with no fixed bottom panel or scroll region.
- `slipfork fmt` preserves exactly one authored blank line between declarations and body items, and
  defaults to 4-space indents; the Zed extension manifest is fixed.
- Logs come from one durable run catalog: failed runs survive, `slipfork logs <image>` reads an
  image build, `-r <id>` selects a run, `--runs` lists them, and each failure ends with one `next:`
  command. The store stays user-writable on a Btrfs-root host.

### Fixed

- `ps` no longer warns when `.forks` is absent.
- The plugin e2e asserts the real drop refusal.

## [0.1.0] - 2026-11-23

### Added

- `slipfork shell <target>` requires its target and forwards terminal size over `SIGWINCH`; piped
  postgres input runs `psql -X -q -v ON_ERROR_STOP=1`.
- State guidance for `running`, `stopped`, `cached`, `up to date` and `orphaned`, each with one
  `next:` command.
- The `# forkfile: 0.1` language: `features` and `on` parity, enclosing `image` scopes, build-time
  `arg`, runtime `env` and `secret()`, `postgres` / `redis` / `s3` resources, `cdn` policies,
  `service` blocks with `route` rules and lifecycle hooks, and `@<tool>` auto-prequels.
- `slipfork up`, `down` and `restart` stream boot phases and leave a failed world running for
  inspection, with one `next:` remedy per failure.
- `slipfork fork` snapshots the project and world data in under 50 ms and boots the fork on
  `http://<fork>--<world>.localhost`; `slipfork drop` reaps it and refuses a dirty checkout.
- `slipfork status` and `ps` render one dynamic-width tree of worlds, domains and nested forks, with
  `--json` parity.
- `slipfork doctor` reports the three host requirements — Btrfs, namespaces, `crun` + `:80` ingress
  — with a `✓ Ready` verdict or one counted remedy per failing row.
- `slipfork fmt` and `slipfork migrate` format and convert `Forkfile`s; `slipfork completions`
  prints bash, zsh or fish scripts generated from the same verb table as `--help`.
- One per-user daemon serves every world behind a stateless `:80` `.localhost` ingress; package
  install hooks enable and start both the per-user daemon and the system `:80` socket for the
  installing user, and rootless installs stay silent.
- Native packages for Debian/Ubuntu (`.deb`), Fedora/RHEL/Rocky/Alma/openSUSE (`.rpm`), Arch
  (pacman + AUR) and Alpine (`.apk`), plus portable glibc/musl archives and a universal installer.
- A standalone `slipfork-lsp` language server with releases for Linux, macOS and Windows.

### Changed

- Packaging is zero-secret: CI builds and install-verifies every package, then stages one
  `offworld-dist` bundle that the organization publisher signs and syncs. Install docs and
  `install.sh` now use only `apt|rpm|apk|arch|dl.offworld-nexus.app`.
- Boot progress uses a fixed `DECSTBM` bottom bar instead of multi-progress: one aligned row per
  task, zero sha256/Dockerfile/hook lines in the terminal, truthful `cached`, and all raw output in
  `<store>/logs/<world>/<id>.log`. `slipfork logs <image>` reads an image build log.
- The status tree lists worlds flat with uniform two-level domains; human output drops ports and
  uptime ages, while `--json` keeps `port`, `started_at_ms`, `url`, `routes` and `orphaned`.
- Every `s3` bucket routes at `http://<bucket>.<world>.localhost`. `cdn <id>` is a cloud binding
  only: locally `<id>.domain` and `<id>.url` resolve to the bucket's own URL, with no separate CDN
  hostname.
- `slipfork up` is idempotent while the `Forkfile` content digest and features are unchanged, and
  otherwise reconciles the world, reaping undeclared pods that showed as `orphaned`.
- `up`, `down` and `restart` take positional targets: `slipfork up [TARGET]`, `down [TARGET]` and
  `restart [TARGET] [-s|--service <SERVICE>]`, where `-s` always names a service. `up` preflights
  the target's `Forkfile` before touching the daemon and ends at `✓ Ready` with no trailing
  reminder.
- `ps` and `status` are honest: stopped checkouts under `.forks/*` show a dim
  `○ <fork>  ~/demo/.forks/<fork>  stopped` row and work with `up <fork>`/`drop <fork>`; a vanished
  checkout shows `! checkout missing — …`; an uncompilable `Forkfile` shows
  `! Forkfile invalid: line:col: …` while live pods stay `running`, with no fabricated `orphaned`
  rows.
- Terminal styling is TTY-aware: ANSI colours appear only on a real terminal with `NO_COLOR`
  unset and `TERM` not `dumb`; `--json` output carries zero escapes.

### Removed

- `slipfork auth` (OSPP pairing) is not part of 0.1.0 and returns in a later release; local
  `secret()` values keep working.
- The `db` and `redis` subcommands are gone. `slipfork shell <target>` is the one interactive entry point:
  real-PTY `bash`/`sh` for services and images, `psql` for postgres databases, `redis-cli` for
  redis, and an exact refusal for S3 buckets.

### Fixed

- The `DECSTBM` boot bar advances through a real 2D VT100 grid, so the prompt returns to the row
  the shell expects and wide glyphs no longer drift the flow cursor.
- A failed `slipfork fork` rolls back atomically: it stops its supervisor and pods and drops the
  registry entry before unlinking snapshots, so no half-booted fork survives.
