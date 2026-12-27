# 02 — The CLI UX

Slipfork runs your cloud environment locally in a box; CI is the clutch. One `clap` tree owns argv, one `Report` renderer owns every terminal and `--json` byte, and every failure ends in one `next:` command.

```console
$ slipfork up
✓ Ready -> http://acme-shop.localhost

$ slipfork restart -s worker
✓ Restarted worker

$ slipfork ps
● acme-shop  ~/projects/acme-shop
  ├─ http://acme-shop.localhost
  │  └─ /api  ->  web  running
  └─ support
     ├─ service      worker  running
     └─ postgres 18  pg      running
        └─ app_db
```

Interactive colour terminals apply one role-based SGR palette, while `NO_COLOR`, `TERM=dumb`, pipes, and `--json` emit zero escapes from Slipfork's own rows (a piped `exec`, with no PTY and `--json` off, passes the child's own bytes through):

| Role | SGR | Tokens |
| :--- | :--- | :--- |
| Settled / live | `32` (green) | `●`, `✓`, `built`, `pulled`, `ready`, `running`, `cached`, `up to date`, `done`, closing `Ready`/`Restarted`/`Stopped`/`Dropped` |
| Transitional / warning | `33` (yellow) | `starting`, `ps`/`status` `stopped`, `orphaned`, `⚠` (a `doctor` warning row), stderr gutter `┃` |
| Failure / refusal | `31` (red) | `✗`, `!`, `error:`, `failed`, `failed at i/n`, `refused` |
| Keywords | `35` / `38;5;132` | Outer verbs (`image`, `setup`, `start`, `hook`, `RUN`) / inner Dockerfile steps (`from`, `copy`, `run`) |
| Links & remedies | `1;4;36` / `36` | Primary `.localhost` URLs (`1;4;36`) / copyable `next:` commands (`36`) |
| Grey (`meta`) | `38;5;244` (never `2`) | `[i/n]`, `n/N`, timings, clocks, paths, `#run_id`, 12-char `sha256:` digests, `•`, `○`, stdout `│`, `database` child names (§3), the `deleting` state word (§3) |
| Redacted (`redacted`) | `38;5;98` (never `2`) | The masked `[REDACTED]` value of a set secret in `slipfork secret list` and `slipfork env`; a value revealed with `--reveal` is plain bold |

The `redacted` role is its own violet so a masked secret never reads as a warning (`33` yellow) or as receded metadata (`38;5;244` grey), and its contrast (`#875fd7`) is about 4.65:1 on black and 4.52:1 on white, clearing the 4.5:1 text threshold on both. Like every role it emits zero escapes under `NO_COLOR`, `TERM=dumb`, a non-TTY pipe, and `--json`.

## 1. `clap` surface, completions and manpage

`clap` (`derive`) is the only argv parser, flag validator and help renderer; there are zero hand-rolled argv loops or legacy aliases. `up`, `down` and `restart` take one optional positional `[TARGET]`, and `restart` adds `-s/--service <SERVICE>`.

`clap_complete` generates `slipfork completions <bash|zsh|fish>` at runtime from the same `Cli::command()`, minus hidden verbs (clap_complete 4.6 ignores `hide`); no completion file is checked in. `clap_mangen` generates the packaged `slipfork(1)` from that same tree, so help, completions and manpage never drift.

`auth` is a hidden, experimental verb: `slipfork auth --help` works when typed, but it is absent from `--help`, the completion scripts and `slipfork(1)`.

## 2. Target resolution for `up`, `down` and `restart`

Resolution is deterministic and happens before any daemon mutation.

### Project root

Every project verb (`up`, `down`, `restart`, `ps`, `exec`, `shell`, `logs`, `env`, `open`, `secret`, `features`, `fork`, `owners`, and `docker`) acts on one project root, found the way git finds `.git`: the nearest folder at or above the working directory that holds a `Forkfile` or an existing `.slipfork` record.

The working directory wins when it holds one, and a `<project>/.forks/<name>` checkout is its own project, so `slipfork up` inside a fork boots that fork. Every project verb resolves this root once, so no two verbs can disagree about which project a subfolder belongs to.

!!! note "No project above the working directory"

    A project verb with no project above the working directory refuses in one line and names each folder it searched:

    ```text
    error: no Forkfile in /home/me/notes/api or any parent folder (searched: /home/me/notes/api, /home/me/notes, /home/me, /home, /)
    next: create a `Forkfile` in your project folder, then run `slipfork up`
    ```

Four surfaces work without a project, and each says so:

- A named TARGET of `up`, `down`, or `restart`, and `drop <name>` of a fork or root, resolves through the daemon's registry from anywhere, so it works outside any project.
- `status` lists every world. `ps` scopes to the project, and outside one it reports that no world is here.
- `doctor` reports the physical working directory and resolves no project.
- `fmt` and `migrate` are path-relative: they edit the file they name, resolved against the working directory.

| Verb | Usage | No target | Bare target resolution |
| :--- | :--- | :--- | :--- |
| `up` | `slipfork up [TARGET] [--no-cache]` | the project's `Forkfile` | `<project>/.forks/<name>`, then a registered world/fork |
| `down` | `slipfork down [TARGET]` | the project's world | `<project>/.forks/<name>`, then a registered world/fork |
| `restart` | `slipfork restart [TARGET] [-s SERVICE]` | every service of the project's world | a live service of the project's world, then `<project>/.forks/<name>`, then a world/fork |

Resolution order for a bare target:

1. **Service of the project's live world:** `restart` only, matching a declared or live service id.
2. **Local fork checkout:** `<project>/.forks/<TARGET>` when that directory exists.
3. **Registered world or fork:** an exact project match, then a unique registry name.

`restart -s <SERVICE>` / `--service <SERVICE>` always names a service, never a world. A bare target that matches a service in the project's live world restarts that service; anything else resolves as a world or fork.

With no target, `restart` restarts every service in the project's world.

```mermaid
flowchart TD
  A["slipfork restart <target>"] --> B{"-s given?"}
  B -->|yes| S["restart service in the project's world"]
  B -->|no| C{"live service here?"}
  C -->|yes| S
  C -->|no| D{".forks/<target>?"}
  D -->|yes| W["restart that fork"]
  D -->|no| E["registered world/fork, else one error + next:"]
```

`up` preflights the project and a `<project>/.forks/<name>` checkout: it compiles that `Forkfile` before contacting the daemon, so an invalid file fails in one line without booting or stopping anything. A registered world or fork is resolved through the daemon's `ps` first.

!!! warning "Worlds and forks are positional"

    There is no world flag and no deprecated alias. `-s` is reserved for services (`slipfork restart -s worker`); a world or fork is named as the positional target (`slipfork down feat-auth`).

## 3. `status` and `ps`: flat worlds, honest rows

Worlds are **flat**: one header per world, a blank line between worlds, and no ports or uptime ages in human output. Every domain has the same shape — its URL, then `<path>  -> <target>  <kind>  <status>`:

```text
● demo       ~/demo
  ├─ http://demo.localhost
  │  ├─ /     ->  web                    running
  │  └─ /api  ->  api                    running
  ├─ http://uploads.demo.localhost
  │  └─ /     ->  uploads  s3 (private)  running
  └─ support
     ├─ service      worker  running
     └─ postgres 18  pg      running
        └─ app_db

○ feat-auth  ~/demo/.forks/feat-auth  stopped  ← demo
  └─ support
     └─ postgres 18  pg      stopped
        └─ app_db
```

Every world frame is its own block after a blank line, so the header grid pads `demo` to the longer `feat-auth` name.

A postgres resource prints one grey (`meta`) child row per `database <db>` block, directly under its postgres resource row. The child glyph indents by `   ` when the resource is last under `support` and by `│  ` otherwise.

A child row is only the database name, never a state word, live or stopped.

`valkey` and `s3` resources print no child row, because they are addressed by their own id. Child rows emit zero escapes under `NO_COLOR`, a non-TTY pipe, and `--json`.

A non-default route mode is the only suffix: `(strip-prefix)`, `(rewrite /v1)` or `(exact)`. `support` holds workers and resources; `--json` keeps `state` (`live`/`stopped`/`broken`/`deleting`), `port`, `started_at_ms`, `url`, `routes` (each `{prefix, port, mode, domain?}`), `orphaned` and `lineage` (immediate parent first, root last). Each postgres entry in `services[]` carries `databases`, an array of the same names in declared order, omitted when empty, for live and stopped rows alike.

A running service also reports where it starts and what changed since. `folder` is the checkout-relative folder it starts in (`.` for the root) and `workdir` is its in-world WORKDIR; both are `null` when no checkout is mounted there. `started_at_ms` is when its pod last launched, and only a relaunch moves it. `url` is the primary world URL plus the first route's prefix, `null` without a route. `running` stays the one state word. `changed_since_start` is the newest code file under `folder` changed since `started_at_ms`, as a checkout-relative path, or `null`. Only `status --json` measures these two fields; any other `ps` call leaves them `null`. Git decides which files count, so `.gitignore` applies. A folder with no `.git` of its own is walked, and `.git`, `.forks`, `.slipfork`, dependency installs, tool caches, and folders named `target`, `build`, `dist` or `out` never count. The answer is `null` when git fails or runs past 2 seconds, or when a walk passes 20 000 entries or 2 seconds. It is always `null` for a service whose run command reloads on its own (`--reload`, `--watch`, `vite`, `next dev`, `nodemon`, `cargo watch`), because that server already picked the edit up. `config_changed_since_up` is the newest `Forkfile` or `Dockerfile` under `folder` changed since the world's last successful `up`, or `null`. A successful `up`, and a `restart` that applies a changed plan, record the time the request began, so an edit it has applied stops showing, and a service that `up` leaves running never goes stale.

Both answers scan git's view of the folder, tracked files plus untracked files that `.gitignore` does not hide, and walk a non-git checkout. Neither reads `.git`, `.forks`, `.slipfork`, `node_modules`, `.venv` or tool caches, so a test run that writes caches never sets them. Human output does not change.

Every fork is a ledger row: a stopped fork prints as a `○` row exactly like a stopped root, and a running one as a `●` header with the grey (`meta`) `← parent ← root` suffix. Dropping a parent re-parents its forks, so the next `ps` reads `salut ← test1`:

```text
● test1    ~/slproj/test1
  └─ http://test1.localhost
     └─ /  ->  web  running

● bonjour  ~/slproj/test1/.forks/bonjour  ← test1
  └─ http://bonjour--test1.localhost
     └─ /  ->  web  running

● salut    ~/slproj/test1/.forks/salut    ← bonjour ← test1
  └─ http://salut--test1.localhost
     └─ /  ->  web  running
```

```text
$ slipfork drop bonjour -f
$ slipfork ps
● test1  ~/slproj/test1
  └─ http://test1.localhost
     └─ /  ->  web  running

● salut  ~/slproj/test1/.forks/salut  ← test1
  └─ http://salut--test1.localhost
     └─ /  ->  web  running
```

A stopped row is stopped by its ledger state alone — no duplicate boolean rides on it — and carries no `supervisor_pid` or `started_at_ms`.

A stopped world (root or fork) still prints its declared postgres resources: the `support` header, then each postgres resource row with the yellow `stopped` word of the palette table above (the `Stopped` outcome in §9.1), then each `database` child in grey (`meta`) with no state word. Nothing else prints under a stopped world: no routed domains, no worker, valkey or s3 rows, and no `orphaned` row.

The subtree comes from the world's current `Forkfile`, and a stopped world with no declared postgres prints its `○` row alone. A stopped world with an invalid `Forkfile` prints its `○` row and the `! Forkfile invalid` row from the table below, with no subtree; a missing `Forkfile` prints the header alone.

When state cannot be honest, `ps` prints the `○` or `!` row for it instead of inventing rows:

| Situation | Row |
| :--- | :--- |
| Fork a crashed `drop` or `gc` left mid-delete | one grey `○ <fork>  ~/demo/.forks/<fork>  deleting` row with no sub-rows and no `!` line; `slipfork drop <fork>` or `slipfork gc` finishes it, and `up` or `fork` refuses it with `next: slipfork drop <fork>` |
| Stopped fork still on disk | neutral `○ <fork>  ~/demo/.forks/<fork>  stopped`, then its stopped postgres subtree when declared |
| Stopped root world still on disk | neutral `○ <world>  ~/<world>  stopped`, then its stopped postgres subtree when declared (its `.forks` family stays visible) |
| Fork checkout vanished | `! checkout missing — run \`slipfork drop <fork>\`, or run \`slipfork gc\` to delete the gone-checkout worlds it can (preview with \`--dry-run\`)` |
| World checkout vanished | `! checkout missing — restore it, run \`slipfork drop <world>\`, or run \`slipfork gc\` to delete the gone-checkout worlds it can (preview with \`--dry-run\`)` |
| Uncompilable `Forkfile` | `! Forkfile:<line>:<col>: <message>`, then its `  next: <remedy>` row |
| Unreadable `Forkfile` | `! Forkfile invalid: cannot read Forkfile: <error>` |

A `!` row sits directly under its world header, live pods keep their `running` rows, and no `orphaned` row is fabricated. A `!` row whose problem carries a remedy prints it as an indented `next:` row directly under it. A stopped fork row is directly usable with `slipfork up <fork>` or `slipfork drop <fork>`.

A root whose checkout is gone is settled by its store, and only `drop` and `gc` (§5) delete data:

- **Store absent:** `slipfork down <world>` removes the row and prints `✓ Removed <world> (checkout and store gone)`.
- **Store still on Btrfs:** `slipfork down <world>` stops it, keeps the row and its data, and prints `next: restore the checkout, or run \`slipfork drop <world>\` to delete it and its data`.
- **Drop:** `slipfork drop <world>` is accepted only for a root whose checkout is gone. It refuses while the root runs or a fork is active, then deletes the family's Btrfs data and rows and prints `✓ Dropped <world> (checkout missing; forks and data deleted)`. A root with a checkout keeps its `drop only removes forks` refusal.
- **Unusable store:** a store that is not Btrfs, is unreadable, or sits under a folder whose disk is unmounted refuses `down` and `drop` with one `next:` line and changes nothing.

A same-name checkout's `up` retires a dead row whose store is absent and boots fresh instead of adopting it. `ps` and `status` stay read-only.

A project root keeps its whole family visible after `slipfork down`: the root row becomes `○ demo  ~/demo  stopped`, followed by its stopped postgres subtree when declared; every stopped `.forks/*` sibling prints its `○` row the same way, and every running fork keeps its `●` header. Inside `~/demo/.forks/<fork>`, `ps` scopes strictly to that one fork, running or stopped.

Inside `~/demo/.forks/feat-auth`, that one row prints the canonical world id `feat-auth--demo`, not the bare checkout name, because no parent header sits above it.

`orphaned` (yellow) appears only after a successful recompile that no longer declares a live pod, and the next `up` clears it. Bare `slipfork` is `status`; with nothing running it prints `○ No worlds running` and exits `0`.

## 4. `up` reconciliation and the append-only status line

Repeating `slipfork up` on an unchanged world is Idle (`~0.1s`): the detector prints `• [1/1] world <w> up to date` plus `✓ Ready -> <url>`, never an image row. Idle requires `<world>/.slipfork-lease.json` to match the fresh plan's head across the `Forkfile`, resolved features, world plan, and every image's `Dockerfile` + copied-context digest.

A matching head with a pod down heals only that service, and `restart` on a matching head recycles pods in place on the leased images without rebuilding. A changed head reconciles while the old world keeps serving, stopping undeclared pods (`orphaned`) and booting changed services only after new heads seal; `--no-cache` rebuilds every image from `FROM` down, and the next plain `up` is cached again.

On a colour TTY the boot narrative is append-only: settled rows are ordinary newline-terminated scrollback lines, and exactly one in-place status line is redrawn (prefixed `\r\x1b[2K`). While a phase runs it carries that phase's live row (counter, verb, target, command, elapsed); between phases it falls back to a panel frame (spinner + a 24-cell bar only when `cols >= 80`, without shearing the counter + `done/total` + `pct%` + label + elapsed clock). Slipfork never emits a scroll region, `\x1b[r`, absolute cursor addressing, DSR, alternate screen, or a screen clear.

```mermaid
flowchart TD
  Scroll["Scrollback: settled [i/n] outer rows + indented n/N build steps, one newline-terminated line each"]
  Status["One status line (Pane-owned): while a phase runs → ⠸ 0/2 · image api · step 3/6 RUN · 1.2s; between phases → [██████░░░░░░░░░░░░░░░░░░]  0/2  25% · [1/2] image api · 1.2s (rewritten with CR + clear-line; 24-cell bar when cols >= 80)"]
  Scroll --- Status
```

- **Two-level `plan` frame:** before the first `started`, the daemon emits `{"event":"plan","rows":[{"kind","name"}…],"total":N}` (`fork` prepends `snapshot` and `branch <name>`; `down`/`drop` announce pods plus teardown). The renderer latches outer `keyword` and `target` widths once from that frame and inner lowercase instruction widths from the planned stage, so columns never shift mid-stream.
- **Outer `[i/n]` and inner `n/N` rows:** outer steps sit at column 0 (`✓ [1/2] image  web  built 3 steps  1.4s  #b7f2a1`); cold image builds open `→ [1/2] image  web  running` and nest indented `  ✓ 1/3 from  python:3.14-slim  <1ms` rows (no `[` brackets, no repeated target), while a cached image emits `✓ [1/2] image  web  cached  8ms` with zero inner rows.
- **Status-line counter:** the counter reads `outer_done/outer_total` while the label reads `[i/n] image <id> · step k/K <VERB>`; inner progress settles into scrollback rows and never widens the status line.
- **Resize and narrow terminals:** `SIGWINCH` re-measures the terminal and `Pane::resize(cols)` re-clamps the one status line and repaints; under `NO_COLOR`/`TERM=dumb` there is no status line at all — rows append plainly with zero `\x1b[` and zero `\r`.

A successful `up` settles the final rows into scrollback, drops the status line, and prints `✓ Ready -> <url>` with no trailing reminder. On failure, `BootTui` expands the failing phase and its full arrival-ordered `│`/`┃` output once, settles the image row at its failing step, and emits one verdict plus one `next:` on stderr:

```text
  ✗ 3/6 run   pnpm run build
    ┃ ELIFECYCLE Command failed with exit code 1.
✗ [1/2] image  backend  failed at 3/6
✗ RUN backend failed (exit 1)
  next: slipfork logs -r 3f9c21
```

`NO_COLOR`, `TERM=dumb` and pipes emit zero `\x1b[` bytes and zero SGR; pipes emit append-only `→`/`✓`/`•`/`✗` rows with zero `\r`, and `--json` is pure NDJSON. These rules cover Slipfork's own rows: a piped `exec` (no PTY, `--json` off) passes the child's own bytes through unchanged.

## 5. Two-tier `fork` and `drop`

`slipfork fork [name]` CoW-snapshots your checkout and world data and reuses parent image subvolumes (`cached`, `~1ms`). `snapshot_ms` is typically a few hundred milliseconds on the reference VM (median about `230ms`); CI asserts the fork is a copy-on-write subvolume and that a checkout 128x larger costs at most 10x as much. Omitting `[name]` derives the slug from the current git branch.

The fork then boots the ordinary `up` path, reaching all 8 demo components ready and first `200 OK` at a median `~6-7s` on the 4-vCPU dev VM (asserted `< 15.0s` ceiling there; app start-up dominates, not the clone); a warm fork prints `cached` images and `up to date` setup/hooks and re-runs nothing.

A failed `fork` rolls back atomically: it stops its supervisor and pods and drops the ledger entry before unlinking snapshots, so no half-booted fork survives. `slipfork drop <name>` stops the fork and deletes its project, data and log snapshots, refusing a dirty checkout without `-f`. It also refuses, before anything stops and again before anything is deleted, a fork that holds commits no other ref keeps: a commit reached from one of the fork's local branches, tags, stash entries or its detached `HEAD`, not from any of its remote-tracking refs, and not from any ref, stash entry or `HEAD` of the parent checkout. A fork with no `.git` of its own holds none. The refusal (`fork-only-commits`) names each holder (`branch`, `tag`, `stash@{n}` or `detached HEAD`) with its commit count on one line, and its `next:` is one copy-pasteable `git -C <parent> fetch` that stores each under a fresh name in the parent: `slipfork/<fork>/...` for branches, stash entries and the detached `HEAD`, and `refs/tags/slipfork/<fork>/...` for tags. A fork whose commits or parent cannot be checked is refused as `fork-commits-unverified`. `fork` refuses a project that is a subfolder of another repository (no `.git` of its own, inside a work tree) before it creates anything, as `fork-subfolder`, with `next:` to put the Forkfile at the repository root, then run `slipfork up` and `slipfork fork` there. A fork that an older build made from such a project has no `.git` of its own inside another work tree, and `drop` refuses it as `fork-state-unverified`, because git would read the enclosing repository's status instead. `-f` overrides all three `drop` refusals.

`drop` is a single-node splice: in `salut ← bonjour ← test1`, dropping `bonjour` re-parents `salut` onto `test1` in the same transaction, so the next `ps` reads `salut ← test1`, `merci ← salut ← test1` keeps serving `200 OK`, and only `bonjour`'s subvolumes are destroyed.

### Files with an owner: `fork --as`

A fork can change any file that has no owner in `CODEOWNERS`. A file with an owner is read-only in the fork, unless you give the fork that owner's identity when you create it.

```text
# .github/CODEOWNERS
/.github/     @xowap
/.opencode/   @xowap
/Forkfile     @xowap @acme/platform
```

```console
$ slipfork fork add-search
• owners  14 paths are read-only in this fork (.github/CODEOWNERS)
✓ add-search (4.9s) -> http://add-search--demo.localhost

$ slipfork fork update-agents --as @xowap,@acme/platform
• owners  this fork may change what @xowap, @acme/platform own (.github/CODEOWNERS)
✓ update-agents (4.8s) -> http://update-agents--demo.localhost
```

`--as` takes a comma-separated list and can be repeated: `--as @xowap --as @acme/platform` is the same list. Write each identity as `CODEOWNERS` writes it, a user, a team or an email; case does not matter.

- **Any one owner is enough.** `Forkfile` above is writable with `@xowap` or with `@acme/platform`.
- **A team is its own label.** `@xowap` does not include `@acme/platform`. Slipfork never asks GitHub who is in a team.
- **An identity is a permission you give, not proof of who is acting.** Anyone who can run `slipfork fork` on the host can give one.
- **It never changes and never spreads.** The rules and the identities are fixed when the fork is created, and a fork of a fork starts with none of its parent's identities.
- **The main world is not affected.** Rules apply to forks only.

`CODEOWNERS` is read as GitHub reads it: `.github/`, then the root, then `docs/`, first file found; the last matching line wins, and a line with no owner makes its path free. A line GitHub would skip as invalid is skipped here too, with a warning that names its line number.

Two things are locked without being listed. No identity unlocks `.git` from inside a world. The `CODEOWNERS` file is locked unless the fork holds the identity that owns it; when no line gives it an owner, it is locked in every fork.

| `fork` notices | Line |
| :--- | :--- |
| `*` has an owner the fork does not hold | `⚠ owners  the whole project is read-only in this fork: * belongs to @acme/team (.github/CODEOWNERS:1)` |
| An identity owns nothing | `⚠ owners  --as @xowpa owns nothing in .github/CODEOWNERS` |
| Owned files that do not exist yet (a missing folder is locked, `03` §7.7) | `• owners  3 owned files do not exist yet: checked by slipfork owners, not locked` |
| Too many single files (`03` §7.7) | `⚠ owners  *.ts matches 4312 files, past the 1000 a fork can lock one by one in total: checked by slipfork owners` |
| Hooks inside the checkout | `• owners  git hooks in .husky/_ are off in this fork` |

!!! warning "`* @team` locks everything"
    Many dev servers write a cache at the project root, so they will not start in such a fork. Leave the folders that forks work in without an owner, on a later line, and prefer folders to single files:

    ```text
    *          @acme/team   # everything is owned: read-only in a fork
    /src/                   # no owner on a later line: forks may change it
    /tests/
    ```

`status` and `ps` show the list in grey (`meta`) after the lineage, `● update-agents  ~/demo/.forks/update-agents  ← demo  as @xowap, @acme/platform`, and nothing when it is empty. `--json` always carries `"identities": []` on a fork.

#### `slipfork owners`: may this fork change it?

`slipfork owners [PATH]...` answers from the fork's fixed rules, and is the one place that decides. With no `PATH` it checks everything the fork changed: uncommitted files, new files, and the commits its `HEAD`, branches and tags hold since its first commit, minus what the parent and the remote-tracking refs reach. A folder is refused when an owned file lies beneath it, and a dangling link is refused.

```console
$ slipfork owners Forkfile src/app.py
✗ Forkfile    owned by @xowap or @acme/platform  refused
✓ src/app.py  no owner
error: this fork may not change Forkfile: it is owned by @xowap or @acme/platform
  next: stop here; only the person who made this fork can allow it, by running `slipfork fork <new-name> --as @xowap` themselves
```

It exits `1` when a path is refused and `0` otherwise. A refusal names every owner that would unlock the file; when several paths are refused, the error line reads `this fork may not change 2 paths` and the `✗` rows name them. Outside a fork every path is allowed. A `PATH` is resolved through symlinks first, and one that ends outside the checkout is refused.

`--json` prints `{"fork","identities":[…],"paths":[{"path","owners":[…],"writable":bool}]}`, and a refusal is the usual `{"error":{"code":"owned-path","message","next"}}`.

`slipfork owners` is for people and scripts: nothing runs it on each host `git` command. It reads the fork's frozen record, never `CODEOWNERS`, and it takes no `--as`, because a fork's identities are fixed when it is made.

#### When a setup step hits a locked file

Tools report a locked file in their own words, `Read-only file system` or `resource busy`. When a failed setup, hook or `exec` prints either one in a fork that has locked paths, the failure says why:

```text
✗ [2/4] setup  web  failed
  ┃ EBUSY: resource busy or locked, rename '/project/pnpm-lock.yaml.2423' -> '/project/pnpm-lock.yaml'
✗ setup web failed (exit 240)
  pnpm-lock.yaml belongs to @acme/platform, and this fork does not have that identity
  next: stop here; only the person who made this fork can allow it, by running `slipfork fork <new-name> --as @acme/platform` themselves
```

| Setup step, with its lockfile locked | Result |
| :--- | :--- |
| `uv sync`, `npm ci`, `pnpm install --frozen-lockfile` with a current lockfile | Works |
| `uv add`, `uv lock`, `pnpm add` | Fails with the message above |
| `npm install`, even with nothing to change | Fails: npm always rewrites `package-lock.json`; use `npm ci` |
| `husky` in a `prepare` script | Prints `could not lock config file .git/config` and exits `0`, so the install goes on |
| `git commit` inside a world | Fails: `.git` is read-only there; commit on the host |

### `gc`: sweep gone-checkout worlds and the unused image cache

`slipfork gc [--dry-run]` is `drop` in bulk plus a cache sweep, so one command clears what a deleted checkout left behind (the `! checkout missing` rows of §3).

Captured from a real run of the shipped binary (the `gc_live` journey, plain output with `NO_COLOR` set):

```text
$ slipfork gc --dry-run
• would delete worlds (2)
  ○ sf7c7c2d7bg  root  /var/lib/slipfork/sfffb02-7c7c2d7b/work/sf7c7c2d7bg               checkout missing
  ○ spare        fork  /var/lib/slipfork/sfffb02-7c7c2d7b/work/sf7c7c2d7bk/.forks/spare  checkout missing
• would clear image nodes (10)
  #1d72e530fd7b  step
  #1ef35df47e5d  step
  #2b9e0b5913d5  image
  #64f7b05c27a8  step
  #786a5f9cfcd1  step
  #a736db90711d  image
  #a9b0900c06d5  step
  #b788b53e9fb6  image
  #d432aa175754  image
  #da828d92ad86  image
• would restart cold (1)
  ○ sf7c7c2d7bs  root  /var/lib/slipfork/sfffb02-7c7c2d7b/work/sf7c7c2d7bs  stopped, its image nodes are cleared
• kept (2)
  ● sf7c7c2d7bb  fork-active
  ● sf7c7c2d7bk  running
✓ Dry run: 2 worlds and 10 image nodes would go; nothing was changed
  next: slipfork gc

$ slipfork gc
✓ [1/2] worlds  gone checkouts  done  2 deleted  17ms
✓ [2/2] nodes   image cache     done  10 cleared  160ms
• kept (2)
  ● sf7c7c2d7bb  fork-active
  ● sf7c7c2d7bk  running
✓ Collected 2 worlds and 10 image nodes

$ slipfork gc
✓ [1/2] worlds  gone checkouts  done  0 deleted  <1ms
✓ [2/2] nodes   image cache     done  0 cleared  1ms
• kept (2)
  ● sf7c7c2d7bb  fork-active
  ● sf7c7c2d7bk  running
✓ Nothing to collect
```

!!! warning "`gc` deletes data and never asks"
    Run `slipfork gc --dry-run` first: it is the only safety valve, because `gc` never prompts, on a TTY or not.

**Worlds.** `gc` deletes the data, pods and ledger rows of each stopped (or broken) fork or root whose checkout is gone and that no refusal keeps, by the same code and the same refusals as `drop`. It also finishes each fork a crashed `drop` left `deleting`, even while that fork's clean checkout remains; a dirty checkout is kept with reason `dirty-fork`, never discarded. Each world it keeps is listed under `kept` with its reason, and the run goes on with the rest.

- **Never touched:** a running world, a root with an active fork or a fork whose checkout still exists, a fork whose checkout lives outside its gone root, and a family on an unusable store (not Btrfs, unreadable, or its disk unmounted). Each is listed under `kept` with its reason, and `gc` goes on with the rest; a `store-unusable` world also prints its cause and `next:` under its row.
- **Not `drop`'s job:** a root or fork that still has a checkout is never a candidate, so `gc` has no `-f` and never discards uncommitted work.
- **Same result as `down`:** a stopped row whose store is wholly absent is forgotten with nothing to delete.

**Image nodes.** `gc` then clears every `<store>/snapshots/` node no running world uses, with zero grace instead of the `24h` window of §6.3.

!!! info "A stopped world with a checkout restarts cold"
    `down` has already unlinked its lease, so the sweep cannot tie a node to a stopped world: whenever the sweep clears a node, every stopped world that keeps its checkout is listed under `cold`, and its next `up` rebuilds what it needs. `gc` keeps the nodes of every running world; while a boot is in flight or a reconcile holds the cache lock, it skips the node sweep, names the cause in `nodes_skipped_reason`, and still deletes the worlds.

**Rows.** A real run streams each phase as `[step/total]` (`worlds`, then `nodes`), with a live spinner and elapsed time on a colour TTY, and a `plan` frame announces both before the first `started`. Each phase row is the shared boot row: its state is `done` and its detail counts what it did (`2 deleted`, `10 cleared`).

A real run then prints the `kept` lines and its verdict; the per-world and per-node lists are a dry-run preview only.

`--dry-run` prints no `[step/total]` rows. It lists worlds, then image nodes (the first 20, then `… and N more`), then `cold`, then `kept`, then one `✓ Dry run:` verdict, and it touches no row, subvolume, pod directory, lease or node.

**Output rules.**

- **No colour off a TTY:** `NO_COLOR`, `TERM=dumb` and pipes emit zero `\x1b[`; `running` is green, `checkout missing` yellow, node keys are the dimmed 12-char digest, and the table widths are measured from the visible text.
- **Nothing to do:** `✓ Nothing to collect` and exit `0`, with no `next:`; any `kept` lines still print above it.
- **`--json`:** pure JSON, no ANSI, `{"cold":[{"world","kind":"root"|"fork","checkout"}],"dry_run":bool,"elapsed_ms":N,"kept":[{"world","reason":"running"|"fork-active"|"fork-checkout"|"fork-outside-root"|"store-unusable","detail"?,"next"?}],"nodes":[{"key","kind"}],"nodes_skipped":bool,"nodes_skipped_reason":string|null,"worlds":[{"world","kind":"root"|"fork","checkout","forks":N}]}`; with `--dry-run` the `worlds` and `nodes` arrays are the ones that would go, and failures stay `{"error":{code,message,next}}`.
- **Exit codes:** `0` for success and for a run that kept worlds; `1` when a deletion fails midway (`next:` names the world and `slipfork gc` as the retry, and every row whose data was not destroyed is kept); `2` for a bad flag.
- **Remedies:** each kept `store-unusable` world prints one cause line and one `next:` naming its store and the retry `slipfork gc`, under its `kept` row; a skipped sweep (a held lock or a boot in flight) prints `next: slipfork gc` once the boot ends, and an unreadable lease (which fails closed and names its file) prints `next:` to repair or delete that file, then run `slipfork gc`.

## 6. Unified real-PTY `shell`, `logs`, `doctor` and the daily verbs

`slipfork shell [TARGET]` is the only interactive entry point for every pod. With a `<target>`, services and images attach a real PTY `/bin/bash` (`(<world>:<target>) \w$ `) or `/bin/sh`, postgres runs `psql`, valkey runs `valkey-cli`, `s3` buckets fail closed on stderr with exit `1`, and an unknown target refuses with one line plus `next:`.

Without a `<target>`, `slipfork shell` picks its image by the cwd with the same rule as `slipfork exec -- <cmd>`, stated once in the cwd paragraph and picked-image table under `slipfork exec` below and not repeated here. After the pick, one service is shelled into as if it were named, and an image with no service gets a one-off PTY pod from that image, as `exec` runs one.

Several services, a tie, and no match refuse in the same one-line plus `next:` shape as that table, with `slipfork shell <service>` (or `<image>` for a tie) in place of the `exec` form. With `--json`, every refusal of bare `slipfork shell` is the same `{"error":{code,message,next}}` as the exec table, using `ambiguous-target` (several services, ties) or `no-target` (no match).

A resource such as `app_db` is never picked by a folder, since a folder never names a database, so it still needs its name; there is no `slipfork sh` alias. A cwd outside any project keeps the existing no-project error, and a cwd inside a moved checkout that matches no image refuses `no-target` and names the valid targets.

`slipfork logs [-f] [-a] [target] [--last N]` merges application `service`s by default, `-a` adds images and resources, and naming one target reads `<store>/logs/<world>/<id>.log` even after a failed `up` or `down`. A followed `-f` survives a reboot: the reboot prints one divider line, the stream reattaches past its newest forwarded timestamp, and `down` ends it with one `stopped` divider and exit `0`. `--last N` tails the last N rendered lines (a followed `-f` implies `--last 20` unless you pass one), and `slipfork doctor` leads with `✓ Ready` or `✗ N issue(s) found` across its five rows `Storage`, `Containers`, `Daemon`, `Domains` and `Process limits` (see Doctor: process limits below). `Storage` judges the current folder and reads the machine's mount table: a `Btrfs mounts:` line lists the Btrfs mounts you can write to (container, overlay, read-only and `/snap` mounts and pseudo filesystems are skipped), capped at five with `· +N more`. In a folder that is not on Btrfs, `Storage` warns (`⚠`) and the verdict still passes when a writable Btrfs mount exists: the headline reads `⚠ Ready, but not in this folder`, `--json` reports `ready: true` with `cwd_ok: false`, and the exit code is 0; with no writable Btrfs mount the row stays `✗`. In a folder on Btrfs, `Storage` reports whether the store its project uses is usable, judged by the same read-only rule `up` applies, and `doctor` creates nothing on disk.

### Doctor: process limits

`Process limits` is the last `doctor` row. It reads the caller's cgroup v2 `pids` counters, the `RLIMIT_NPROC` and `RLIMIT_NOFILE` soft limits, and the kernel's `pid_max` and `threads-max`, so a host near its task cap is named before a boot fails on it.

On a healthy host the row is one line:

```text
✓ Process limits · 312/20863 tasks · nofile 1048576
```

Each fact has a warning level (`⚠`) and a failure level (`✗`), and the row takes the worst level of its facts. A `⚠` row exits `0` and leaves the `✓ Ready` header alone, while a `✗` row counts toward `N issue(s)` and exits `1`.

```text
⚠ Process limits · pids 312/1351 (cap below 2048) · nproc soft 1351 (below 2048)
     next: see https://offworldnexus.github.io/slipfork/troubleshooting/#out-of-process-slots
```

The floors come from measurements on the lab VM: one world with postgres, mailpit and two s3 buckets held 26 tasks, and the full demo stack extrapolates to about 60.

A `max` value means unlimited and trips nothing, and an unreadable file omits its fact without failing the row.

| Fact | Warn `⚠` | Fail `✗` | Why |
| :--- | :--- | :--- | :--- |
| cgroup `pids.max` | `< 2048` | — | 8 worlds at about 60 tasks is about 500, a parallel `cargo test --workspace` adds about 1000, and the rest is margin |
| `RLIMIT_NPROC` soft | `< 2048` | — | the same floor, since it caps the same user's tasks |
| `pids.current` / `pids.max` | `≥ 80%` | `≥ 95%` | little room to start the next pod; at 95% the next spawn is likely to fail |
| `pids.events` `max` | `> 0` | — | the cap has refused spawns since the cgroup was created; the evidence counts them |
| `nofile` soft | `< 1024` | — | below the classic default; postgres, a dev server and s3 pods need hundreds per world |
| `kernel.pid_max` | `< 32768` | — | a small embedded or legacy default, not the cap on a typical desktop |
| `kernel.threads-max` | `< 32768` | — | the same as `pid_max` |

When several facts trip, the evidence line lists each one short, such as `pids 1290/1351 (95%) · 46211 refusals since the cgroup started`, and every `⚠` or `✗` row points to the same page.

With `--json` this row is the `checks[]` entry (§7), carrying `name`, `ok` (`true` for a warning), `detail`, `next` and `warn` (on this row only).

Its `limits` object carries the raw numbers: `pids_current`, `pids_max` (`null` = unlimited), `pids_events_max`, `nproc_soft`, `nofile_soft`, `pid_max`, `threads_max` and `cgroup`. A key is omitted when its file cannot be read.

### Per-step run ids

Every step that executes work (`image` `built`/`pulled`, `setup`, and every `hook`) mints one 6-character lowercase hex `run_id`, streams stdout/stderr into `<store>/logs/<world>/runs/<run_id>.log` + `.idx`, and appends one catalog record to `runs/index.jsonl`. `cached` and `up to date` steps ran zero commands, so they mint no id and write no run files.

Boot rows reserve a trailing 7-cell `#id` slot (`38;5;244`) for executed steps, and a step failure ends in one verdict plus one `logs -r` remedy:

```text
✓ [1/3] image  backend  built 4 steps  4.1s  #b7f2a1
✗ [2/3] setup  backend  failed
  ┃ error: Failed to resolve dependencies
✗ setup backend failed (exit 1)
  next: slipfork logs -r c91e04
```

`slipfork logs -r [<id>|last|failed]` replays one recorded run (`c91e04`, `#c91e04`, `last`, or `failed`), honouring `--since`/`--until`/`-t`/`--json`; bare `-r` defaults to `failed`.

An image build replays as one `#<id>  image  <target>  <started>` header, one local-clocked row per executed instruction with `│`/`┃` child output beneath it, and one closing verdict:

```text
#b7f2a1  image  backend  2026-11-22 23:09:12

  23:09:12.104  1/4 FROM python:3.14-slim
  23:09:12.118  2/4 COPY . /app
  23:09:12.290  3/4 RUN sh -c "npm run build"
  23:09:12.517 ┃ npm ERR! code ELIFECYCLE

✗ RUN backend failed (exit 3)
```

Setup and hook runs keep `#<id>  setup  <target>  <command>  <started>` and settle with `✓ setup backend done (1.8s)` or one failure verdict; a closed stdout (`… | head -1`) exits `0` quietly. With no failed record, bare `-r` fails closed with `error: no failed run in this world` and `next: slipfork up`; `slipfork logs --runs` renders the borderless catalog table:

```text
#run_id  kind   step             status  duration  recorded
#b7f2a1  image  backend          built       4.1s  2026-11-22 23:09:12
#c91e04  setup  backend uv sync  failed      84ms  2026-11-22 23:10:03
```

| Command | Behaviour |
| :--- | :--- |
| `slipfork up [TARGET] [--no-cache]` | Boot the project, `<project>/.forks/<name>`, or a registered world/fork; preflight `Forkfile` first; `--no-cache` rebuilds every image step |
| `slipfork down [TARGET]` | Stop the project's world or the named world/fork; remove run subvolumes, keep data and logs. A root whose checkout and store are gone is removed; one whose checkout is gone but whose store is alive is stopped and kept (`drop` or `gc` deletes it) |
| `slipfork fork [name] [--as <IDENTITY>[,…]]...` | Snapshot and boot a fork; `--as` lets it change the files those `CODEOWNERS` owners own (§5) |
| `slipfork owners [PATH]...` | Say whether this fork may change each path, or everything it changed; exit `1` when one is refused (§5) |
| `slipfork drop <root>` | Delete a root whose checkout is gone, with its forks, Btrfs data and rows; refused while it runs or a fork is active. A root with a checkout is refused |
| `slipfork gc [--dry-run]` | Delete each stopped gone-checkout world that `drop` would delete, keeping the rest with a reason, then clear image nodes no running world uses (§5); `--dry-run` lists both and changes nothing |
| `slipfork restart [TARGET] [-s SERVICE]` | Restart one service, a world/fork, or every service of the project's world through the append-only status line |
| `slipfork logs [-f] [-a] [-t] [--since <ms>] [--until <ms>] [--last <N>] [targets]...` | Services by default; `-a` adds images and resources; several targets merge in timestamp order; `--last N` tails rendered lines and `-f` implies 20 unless explicit |
| `slipfork logs -r [<id>\|last\|failed]` | Replay one catalog run (`#<id>` accepted) with local wall-clock rows, `│`/`┃` gutters, and one verdict; bare `-r` means `failed` |
| `slipfork logs --runs` | Borderless `#run_id`, kind, step, status, duration, recorded table of every executed step |
| `slipfork shell [target]` | PTY bash/sh, `psql`, `valkey-cli`; refuses `s3` and unknowns. Omitted `target`: the cwd picks the image (below) |
| `slipfork exec [target] -- <cmd>` | Ad-hoc command inside `target` (a service or image) with a real PTY on a terminal; exit code forwarded. Omitted `target`: the cwd picks the image (below) |

`slipfork exec` allocates a real kernel PTY whenever stdin and stdout are terminals and `--json` is off; `-i` fails closed without both terminals, and `--no-interactive` keeps a plain pipe. The PTY relay forwards the child's own escapes untouched while Slipfork's own rows obey `NO_COLOR`. A client killed or interrupted before its command ends cancels it: the world kills the command and every process still descended from it within a few seconds (one that detached first may survive), and the service and the world keep running; a command that ends normally leaves its background processes alone.

With no target, `slipfork exec -- <cmd>` picks an image by the cwd, and only build contexts are eligible: the context of `image <id> <dir> { ... }` is `<dir>`, and that of the implicit `image <id> { ... }` (no folder) is `./<id>` (`Image::context_dir()`); both are eligible. A `from` image is never picked, and a context outside the checkout never is. A context matches when it equals the cwd or contains it, compared component-wise on the cwd relative to the project checkout (a cwd under `.forks/<name>/` uses that fork's checkout), so `front` never matches `frontend/` and the longest match wins. A service belongs to the image whose `image` block declares it (`service.image` in the world plan), and a cwd outside any project keeps the existing no-project error.

| Picked image has | Result |
| :--- | :--- |
| one service | Execs into that service, as if it were named |
| no service | Runs as `slipfork exec <image-id> -- <cmd>` does today: a one-off pod from that image |
| several services | Refuses: one line, then one `next:` line listing the services, comma-separated and sorted |
| a tie with another image of the same context length | Refuses: one line, then one `next:` line, `run \`slipfork exec <image> -- …\` with one of: …`, listing the tied images sorted |
| no image matches the cwd | Refuses `no-target`: one line, then one `next:` line listing the valid targets, services then images, each sorted; with zero declared targets, the existing `slipfork status` remedy. With no Forkfile, `no-forkfile` and its create-a-Forkfile remedy |

A not-running service or world gives the same result as naming it today, so `no-world` applies when no world or fork row exists. `slipfork exec web -- <cmd>` is unchanged, `slipfork exec web` without `--` still points to `slipfork shell web`, and `slipfork shell <target>` names its target explicitly, while bare `slipfork shell` picks by the cwd (§6). Bare `slipfork exec` without `--` keeps its existing usage refusal, and every refusal here is a `--json` error `{"error":{code,message,next}}` using the existing `ambiguous-target` (several services, ties) or `no-target` (no match) code. The match lives in `ExecResolve::pick_by_cwd` (`daemon/lifecycle/stream/cwd.rs`), fed by the build-context field on `ExecDecl` (`daemon/lifecycle/plan/exec.rs`), and the project root comes from `slipfork_world::project_dir`, resolved once in `Session::new`.

```bash
slipfork exec api -- uv run ipython               # interactive REPL on a real PTY
cd notes && slipfork exec -- uv add 'psycopg[binary]'   # image notes (context .)
cd notes && slipfork shell                            # the image whose context holds notes/
echo 'select 1;' | slipfork shell app_db          # piped stdin still streams into psql
slipfork exec --no-interactive api -- python3 -c 'import sys; print(sys.stdin.isatty())'  # False
```

### Features

`dev` is built in and active for every `up`, `fork` and `env`. `slipfork features` prints the resolved set with `IMPLIES` and persists edits (`+mail`, `-dev`, `enable`, `disable`, `reset`) into `.slipfork/features.json`.

`up`, `fork` and `env` accept `-F/--features` and `--no-default-features` (`up` and `fork` persist; `env` evaluates only, and forks inherit the parent's `.slipfork/features.json`). With `dev` active Slipfork bind-mounts the live checkout; with `dev` off nothing is bound and pods run their image's native `ENTRYPOINT`/`CMD`. A managed `pnpm`, `npm` or `bun` install that then finds no `package.json` says the checkout is not mounted because `dev` is off, and names the fix: `slipfork features +dev`, then `slipfork up`.

## 7. Terminal gate split and `--json`

- **Modes:** a colour TTY owns exactly one in-place status line (prefixed `\r\x1b[2K`; while a phase runs it is that phase's live row — counter, verb, target, command, elapsed — and between phases it is a panel frame of spinner + a 24-cell bar only when `cols >= 80` (dropped without shearing the counter) + `done/total` + `pct%` + label + elapsed clock) while settled rows append to scrollback; `NO_COLOR` / `TERM=dumb` emits append-only plain rows with zero `\x1b[` and zero `\r` (no rewritten line); a pipe emits append-only rows with zero `\x1b[` and zero `\r` (Slipfork's own rows only: a piped `exec` passes the child's own bytes through); `--json` serializes the same typed `Report` events and final payload.
- **Plan frame:** `up`, `restart`, `fork`, `down`, `drop`, and `gc` stream `{"event":"plan","rows":[{"kind","name"}…],"total":N}` before the first `started`; `--json` forwards it verbatim with zero escapes.
- **Payloads:** `up`/`restart` → `{world, url, elapsed_ms, nodes:[{kind,name,state,duration_ms}]}` (`up` adds `no_cache`); `down` → `{world, elapsed_ms, removed}` (`removed` is true only when a gone root's row was removed); `fork` → `{fork, world, project, url, elapsed_ms, snapshot_ms, identities}`; `owners` → `{fork, identities, paths:[{path, owners, writable}]}` (§5); `drop` → `{dropped, elapsed_ms}`; `gc` → `{dry_run, worlds, nodes, cold, kept, nodes_skipped, nodes_skipped_reason, elapsed_ms}` (§5); `doctor` → an object carrying `ready`, `cwd_ok`, `btrfs_mounts` and `checks:[{name,ok,detail,next?}]` (the `Process limits` entry adds `warn` and `limits`, §6); `status`/`ps` → `{worlds:[...]}`, whose postgres `services[]` entries carry `databases` (§3) and whose forks carry `identities` (§5); failures → `{"error":{code,message,next}}`.
- **Ephemeral daemon:** auto-start emits one `Entry::Notice` (`•`, `38;5;244`) on stderr through `ReportRenderer` when the user service is not enabled (`docs/install.sh` and distro packages enable both units).

## 8. Docker-compatible registry verbs

`slipfork docker` is a Docker-shaped surface, never a daemon claim: no `dockerd`, no socket, and no second build pipeline. Every image path reuses the daemon's `OciPuller`/`NativeImageBuilder` and sealed snapshot store.

| Command | Behaviour |
| :--- | :--- |
| `slipfork docker login [HOST] [--username USER] [--password-stdin]` | Default `docker.io`; verifies through the registry probe, then saves `0600` |
| `slipfork docker logout [HOST]` | Removes the host from `<config>/slipfork/registries.json` (`~/.docker/config.json` stays read-only fallback) |
| `slipfork docker list` | Borderless `HOST USERNAME` report table; never prints a secret |
| `slipfork docker images` | Borderless `SOURCE NAME IMAGE` report table (`sha256:<12-hex>` in `38;5;244` for humans, full digest in `--json`) |
| `slipfork docker pull <REFERENCE>` | Pulls into the sealed store through the report stream and prints `sha256:<12-hex>` (`38;5;244`) |
| `slipfork docker build <COMPONENT> [--target STAGE] [--no-cache]` | Builds one `Forkfile` image through the same inner-step report rows as `up` and prints `sha256:<12-hex>` (`38;5;244`) |

`login` reads from `--password-stdin` or a no-echo TTY prompt, never argv, and fails closed as one error plus `next:` without writing on bad credentials. `--json` emits `{"host","username","stored":true}` (`login`), `{"host","removed"}` (`logout`), arrays with full `sha256:<64-hex>` digests (`list`/`images`), and NDJSON `step`/`log` frames followed by `{"component","target","image_id","cache_key","digest?","rootfs","cache_hits","cache_misses","no_cache"}` (`build`).

## 9. One Report Layer

Every CLI surface — live `up`/`restart`/`fork`/`down`/`drop`, `docker`, `logs`, `status`/`ps`, `doctor`, `env`, `secret`, `features`, `open`, `fmt`, `migrate`, and `main`/usage errors — speaks through **one** typed `Report` model and **one** `ReportRenderer` (`crates/slipfork/src/ui/report/`). No command formats raw SGR codes, guesses column widths, or calls `println!`/`eprintln!` directly, so state, colour, alignment, and `next:` remedies cannot drift.

```mermaid
flowchart LR
  Daemon["Daemon / Host Facts\n(typed events, epoch ms, zero ANSI)"] --> Report["Report\nSections + Rows(Outcome) + Verdict/Failure"]
  Report --> Renderer["ReportRenderer\n(Terminal + Palette + Table + WallZone)"]
  Renderer -->|Interactive / Plain| Term["Terminal / Pipe\n(one status line + append rows + 1 stderr Failure)"]
  Renderer -->|Json| Json["--json\n(NDJSON frames + final object / error JSON)"]
```

### 9.1 Vocabulary: `Report`, `Row`, and `Outcome`

A `Report` is `{ sections: Vec<Section>, verdict: Option<Verdict>, remedy: Option<String> }`, where `Verdict` pairs `Outcome::Ok` with a closed `VerdictKind::{Ready, Forked, Restarted, Stopped, Dropped, Collected, Built, Pulled, Set, Unset, LoggedIn}` (green `32`) or `Outcome::Failed`/`Refused` with `Failure`, and each `Section` pairs an optional header with ordered `Entry` items (`Row`, `Stream { indent, stream, line, ts_ms }`, non-`-v` `Notice { stream, text }`, or `-v` `Note(String)`). Each `Row` carries `{ level, counter, keyword, target, state: Outcome, command, timing, id }` (`level` is `Outer` `[i/n]`, `Inner` indented `n/N` substep without target, or `Tree` branch); **both `icon` and the state word/SGR derive strictly from `Outcome`**, never a free string:

| `Outcome` variant | Icon & SGR | State word & SGR | Contract |
| :--- | :--- | :--- | :--- |
| `Ok(Done)` | `✓` green (`32`) for `Built`/`Partial`/`Pulled`/`Ready`/`Running`/`Starting`/`Settled`/`Restarted`/`Stopped`/`Step`; grey (`meta`, `38;5;244`) `•` for `Declined`; cyan `•` (`36`) for `Finished`; `●` (`32`) on live world headers | `Done::{Built { steps }, Partial { cached, built }, Pulled, Ready, Running, Starting, Settled, Restarted, Stopped, Declined, Finished, Step}` → `built N step(s)`, `cached N · built N`, `pulled`, `ready`, `running`, `starting`, `done`, `restarted`, `stopped`, `up to date`, `finished`, or empty (`Step`) (state words `32`, `stopped` `33`) | Executed work succeeded (`Ok` and `Cached` are the **only** producers of `✓`) |
| `Cached` | `✓` green (`32`) | `cached` green (`32`) | Completed cache hit (`0` steps executed, never `built N`, no `#run_id`) |
| `Skipped` | `•` neutral (`38;5;244`) | `up to date` green (`32`) | Lease/effect key matched (`0` commands run, no `#run_id`) |
| `Running` | `⠋..⠏` TTY / 4-frame ASCII spinner / `→` pipe (unstyled) | `running` green (`32`); `starting` yellow (`33`) on booting `ps` pods | In-flight phase row prior to settlement |
| `Failed { at }` | `✗` red (`31`) | `failed` or `failed at i/n` red (`31`) | Started work failed at optional inner step `(i, n)` |
| `Refused` | `✗` red (`31`) | `refused` red (`31`) | Rejected before execution (`Forkfile`, dirty fork, target, TTY) |
| `Problem` | `!` red (`31`) | no state word; the reason lives in `target`/`command` | A `ps`/`status` health row the caller explains in place |
| `Stopped` | `○` neutral (`38;5;244`) | `stopped` yellow (`33`) | Inactive world/fork or `○ No worlds running` in `ps`/`status` |
| `Orphaned` | `•` yellow (`33`; omitted on indented `ps` rows) | `orphaned` yellow (`33`) | Live pod removed from `Forkfile`, awaiting next `up` |
| `Warned` | `⚠` yellow (`33`) | no state word; the evidence lives in `target`/`command` | A `doctor` row that still works but sits near a limit; never counted by the `✗ N issue(s)` verdict, and exits `0` |

### 9.2 Single renderer ownership & impossible states

`compose.rs` resolves `Terminal { cols, rows, mode, stdin_tty }` once at startup and forwards `SIGWINCH` geometry updates into `ReportRenderer` as `Resize { cols, rows }` values, so no print site calls `ioctl` or `/proc`. `ReportRenderer` is the sole owner of `Palette` (`pub(super)` inside `ui`), `UiMode`, ANSI-stripped `Table` measurement (padding outside SGR resets so `strip_ansi(&styled) == plain`), outer `[i/n]` and inner `n/N` lowercase keyword alignment, stream gutters (`│` stdout `38;5;244`, `┃` stderr `33`, indent `2` outer / `4` inner), and blank lines (`\n\n\n` is impossible: one blank line separates `ps` worlds and non-empty `logs -r` bodies, and failure blocks follow the last row with zero blank padding).

!!! warning "Impossible states enforced by types"

    `Row` has no `icon` or `state: String` field, and `Done::built_or_cached(executed)` maps `0` executed steps (`cache_misses == 0`) to `Outcome::Cached` (`✓ … cached`) and `n >= 1` to `Outcome::Ok(Done::Built { steps: NonZeroUsize })` (`✓ … built N step(s)`).

    A mixed image settles as `Outcome::Ok(Done::Partial { cached, built })` and renders `cached N · built M`; a `ps`/`status` health row uses `Outcome::Problem` (`!`).

    Each step settles through `StepSettlement` (`Completed { done, duration, run_id } | Cached { duration } | Skipped { duration } | Failed(FailureFacts)`).

    `FailureFacts { code, kind, phase, target, at, exit_code, run_id, reason, next }` projects the boot pane's failure block through `FailureFacts::boot_lines`: one `Palette`-styled `✗ <VERB> <target> failed (exit N)` verdict, the `-v`-only grey `  runtime: <plumbing>` row, and one indented `next: <cyan command>`. `--json` failures stay `{"error":{code,message,next}}`.

The raw OS error of an out-of-process-slots failure rides the same `runtime:` row (§9.6) on every path, world boot included, so `-v` is the only switch that shows it. The `--json` projection never carries it.

### 9.3 Injected local wall clock (`WallZone`)

Daemon events and run logs store epoch milliseconds (`ts_ms: u64`) only; neither the daemon nor any print site calls `Utc::now`, `tzset`, or `libc::localtime_r`. `compose.rs` composes one plain `WallZone` from `$TZ` / `/etc/localtime` through `jiff::tz::TimeZone` (`from_time_zone`, plus `named` and `fixed` constructors) once at startup — zero `*Clock` types, zero `unsafe` — and injects it into `ReportRenderer` to format local `YYYY-MM-DD HH:MM:SS` (`-t`, `--runs`, replay headers) and `HH:MM:SS.mmm` (replay rows).

Unit tests pin `WallZone::from_time_zone`, `named`, and `fixed` against fixed epoch integers across CET/CEST DST boundaries in safe parallel Rust, and CLI lab journeys pass `.env("TZ", "Europe/Paris")` to `Command::new`.

### 9.4 Streaming performance, daemon boundary & two-level `up`

- **Bounded live work, zero re-render:** column widths latch once from `plan`, `planned_instruction_width`, or `roster`; settled rows and piped/replay `Entry::Stream` lines flush once and drop (`BrokenPipe` shuts down the stream and exits `0`), while the only rewritten bytes are that one status line (`\r\x1b[2K`); every settled row is written once to scrollback.
- **Escape-free daemon facts:** `__daemon` and `__supervise` strip child CSI escapes on captured build/hook lines, never construct `Palette`, and send typed `FailureFacts` instead of `"...\nnext: ..."` strings.
- **Intact two-level `up` plan:** `RowLevel::Outer` (`[i/n]`) and `RowLevel::Inner` (`n/N`) share `BootProgress`, whose `(outer_done * inner_total + inner_settled)` fill clears `building` atomically when the image's single outer slot settles.

### 9.5 Shipped module map, ownership & mechanical grep gate

| Shipped surface | Owning module (`ui/report/`) | Deleted legacy |
| :--- | :--- | :--- |
| Live `up`/`restart`/`fork`/`down`/`drop` boot narrative | `boot/` `BootTui` (the one append-only narrative) over `Pane` (sole owner of the `\r\x1b[2K` status line) + `BootProgress`, `StepSettlement`, `FailureFacts`, `ConnectNotice::Ephemeral { color }` | `boot/failure.rs`, `BootTui` `Palette`/`println!`, `Node { success, state }`, `ImageEnd`, `ImageTally` `self.total` bug, `world::fail` |
| `docker build`/`pull`, `logs`, `logs -r`, `--runs` | `ReportRenderer` inner-step + `Stream` rows, `StreamRenderer`, 12-char digest `Table`/`Column`/`ColumnWidths` | `commands/docker/printer.rs` (`EventPrinter`), `commands/streams/render.rs`, SGR-`2` `paint` in `runs.rs`, raw `eprintln!` in `exec.rs` |
| `status`/`ps` trees, `doctor`, `env`/`secret`/`features`/`open`/`fmt`/`migrate`, `main`/usage errors | `Report`, `Section`, `Entry`, `Row`, `Outcome`, `Done`, `Counter`, `Verdict`; public re-exports `Palette`, `Table`, `Failure` from `ui/report/mod.rs`; only the `paint`, `table`, `failure` helpers are `pub(super)` | `ui/failure.rs` (`split_remedy`, `failure_block`), hand-rolled clock types, `status::rows::State`, `Session::{fail,report,report_details}` |
| Wall clock | `WallZone` (`from_time_zone`/`named`/`fixed`) injected into `ReportRenderer` | `unsafe` `tzset`/`localtime_r` |

**Grep gate (`tools/guard.py`):** zero `println!`, `eprintln!`, `print!`, or `eprint!` under `crates/slipfork/src/**`, with exactly four allowlisted sinks — `ui/report/render.rs`, `ui/report/exit.rs`, `daemon/**`, and `world/supervise.rs` — so no CLI module prints raw and every byte flows through the typed `Report` layer.

### 9.6 Out of process slots: the friendly spawn error

A spawn that fails with `EAGAIN` (`os error 11`) or `ENOMEM` (`os error 12`) from fork, clone or exec prints one line instead of the raw OS text:

```text
error: the host ran out of process slots: /user.slice/user-1000.slice/user@1000.service pids 1351/1351
next: slipfork doctor
```

Every spawn site routes its OS error through `ProcessSlots` (`03-under-the-hood.md` §5), and its numbers are read at failure time through `HostEnv`. The covered sites are daemon auto-spawn, the `__supervise` spawn behind `up`, world boot (`unshare`, `slirp4netns`), pod launches and `run-once` pods (setup, hooks) through the world control socket (`crun`), `exec` and PTY `shell`, one-off `exec` pods, and the daemon's one-shot `crun` containers (image-build steps, the `initdb` seed of `03` §6.2).

With an unlimited or unreadable cgroup the line reads `error: the host ran out of process slots: the per-user process limit was reached`, with the same `next:`. The cgroup and its numbers are shown only when that cgroup is at least 95% of its finite `pids.max` (the doctor's fail level); a cgroup below that reads the generic line, because another limit such as `RLIMIT_NPROC` refused the spawn. On every covered path, world boot included, the raw `os error` text moves to the `-v` `runtime:` row (§9.2). The plain line never shows it.

`--json` failures carry `{"error":{"code":"out-of-process-slots","message":"the host ran out of process slots: …","next":"slipfork doctor"}}`.
