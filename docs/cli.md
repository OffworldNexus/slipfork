# CLI

Every command renders one domain tree and fails with one `next:` line. World verbs talk to one
per-user daemon; `docker login|logout|list|images`, `fmt`, and `migrate` run in-process without
contacting it. `docker pull` and `docker build` stream from that daemon like `up` does.

```console
$ slipfork up
✓ Ready -> http://acme-shop.localhost

$ slipfork up feat-auth
✓ Ready -> http://feat-auth--acme-shop.localhost

$ slipfork restart -s worker
✓ Restarted worker

$ slipfork status
● acme-shop  ~/projects/acme-shop
  ├─ http://acme-shop.localhost
  │  └─ /api  ->  web                    running
  ├─ http://uploads.acme-shop.localhost
  │  └─ /     ->  uploads  s3 (private)  running
  └─ support
     ├─ service      worker  running
     └─ postgres 18  pg      running
        └─ app_db
```

```mermaid
flowchart LR
  CLI["slipfork CLI"] -->|"daemon.sock"| D["per-user daemon"]
  D --> W["World namespace"]
  W --> S["service pods (crun)"]
  W --> R["pg · valkey · s3"]
  D --> I["stateless localhost router"]
  I --> S
```

## Daily verbs

Every verb accepts `-v` (adds supervisor pid and resource detail) and `--json`. Run
`slipfork <verb> --help` for the full flag list on your installed binary.

### Boot and stop a world

| Verb | What it does |
| :--- | :--- |
| `slipfork up` | Boot the project's world, a fork checkout, or a registered one |
| `slipfork down` | Stop a world and every pod in it; data and logs are kept |
| `slipfork restart` | Restart one service, a world or fork, or every service of the project's world |

```text
slipfork up [TARGET] [-F FEATURES] [--no-default-features] [--no-cache]
slipfork down [TARGET]
slipfork restart [TARGET] [-s SERVICE]
```

For `up` and `down`, `TARGET` is the project's `Forkfile`, a `<project>/.forks/<name>` checkout, or a
registered world or fork. For `restart` it can also be a service id.

Without a target, `down` stops the project's world and `restart` restarts every service in it.

### `up` or `restart`

`up` compares the world with its plan, and acts on the first case that applies:

- No live world, no pod directory, a supervisor process that is gone, or a control socket that does not
  accept a connection: `up` boots the world.
- A changed plan, `--no-cache`, a service without its pod bundle, or a `uv` environment missing on disk:
  `up` reboots the world.
- Otherwise the plan matches. `up` checks each service: when all are healthy it prints `up to date` and
  leaves the pods running; when some are down, it restarts only those and returns once each one answers.
  A service that exits, or does not open its port within 30 s, fails `up` with `next: slipfork logs <id>`.

The plan is made of:

- the canonical `Forkfile` and the features that `-F` resolves to;
- each image's `Dockerfile` and its resolved build `arg`s, a service port or domain included;
- the files that a `COPY` or `ADD` in that image reads from its build context;
- for each `uv` setup step, its lockfile and `pyproject.toml`.

Editing a file that no `COPY` reads does not change the plan. In a checkout that is bind-mounted at
`/project`, `up` therefore still reports `up to date` after an edit to `app.py`:

```console
$ sed -i 's/hello v1/hello v2/' app.py
$ slipfork up
• [1/1] world  acme-shop  up to date  <1ms
✓ Ready -> http://acme-shop.localhost
```

When the plan changed, `up` reboots the world: every service restarts, including the ones you did not
edit. Image layers stay cached and resource data is reused, so postgres keeps its databases.

`restart` recycles the world's pods, or one service with `-s`, and prints no image or resource steps.
Use it when a source edit in a mounted checkout needs a fresh process, because the service has no reload:

```console
$ slipfork restart
✓ [1/1] restarting  acme-shop        restarted  927ms
✓ [ 9/11] start     api              running  267ms
✓ start     cache            running  267ms
✓ start     pg               running  307ms
✓ [11/11] start     web              running  916ms
✓ [10/11] start     worker           running  927ms
✓ Restarted acme-shop (5 pods)
```

`restart` returns once each restarted service answers under the same rule `up` applies to its boot. A service with a port is ready once a server keeps a connection to it open, so a dev server that briefly binds its port at startup, as Vite does, is waited for until it really listens. Postgres must accept on its socket and answer for its databases, and a portless service passes once its 650 ms crash window ends without it exiting.

A service that exits while it starts, or never answers within 30 s (postgres's socket within 10 s), fails `restart` with one line and `next: slipfork logs <id>`.

??? note "`up --no-cache` rebuilds every image for one run"

    It skips every sealed image and step lookup, re-executes every `Dockerfile` instruction and
    replaces the same-key subvolume before booting. The next plain `slipfork up` is cached again.

    `slipfork docker build app --no-cache` does the same for one component through the per-user
    daemon.

??? note "`down` when the checkout is gone"

    A root whose checkout and store are both gone is removed. A root whose checkout is gone but whose
    store is alive is stopped and kept until `drop` deletes it, or `gc` does when it can.

    A fork whose checkout is gone and whose store is absent is removed. A fork whose store still
    exists is kept, marked stopped, with `next: slipfork drop <fork>`.

### Fork, drop and gc

| Verb | What it does |
| :--- | :--- |
| `slipfork fork` | Snapshot code and world data, boot the fork on its own URL |
| `slipfork drop` | Stop a fork and delete its snapshots and row |
| `slipfork gc` | Delete the stopped gone-checkout worlds it can, plus unused image nodes; `--dry-run` lists both and changes nothing. Each world it keeps is listed under `kept` with its reason |

```text
slipfork fork [NAME] [--as IDENTITY]... [-F FEATURES] [--no-default-features]
slipfork drop <NAME> [-f]
slipfork gc [--dry-run]
```

`NAME` defaults to the checkout's git branch for `fork`. `-f` (`--force`) makes `drop` discard
uncommitted changes in the fork checkout, and the commits that exist only in it.

`fork` needs the project at a repository root. A project that is a subfolder of another git repository (no `.git` of its own, inside one) cannot be forked: `fork` refuses it before it creates anything, with a `next:` to put the Forkfile at the repository root and fork there.

The `fork` rows report two tiers: `snapshot_ms` for the CoW clone (typically a few hundred
milliseconds on the reference VM, median about `230ms`, in the same order of magnitude however large
the project) and `elapsed_ms` for the full 8-component boot (`~6-7s` median on the 4-vCPU dev VM, asserted `< 15.0s`; app start-up dominates, not the clone). A warm fork
prints `cached` images and `up to date` setup/hooks and re-runs nothing.

??? note "What `drop` deletes, and what it refuses"

    A fork is deleted with its data and row. A live fork is stopped first. A dirty fork (uncommitted
    changes or untracked files) is refused unless `-f`, and so is a fork that holds commits only it
    keeps (below). Both refusals happen before anything stops.

    A root whose checkout is gone is deleted with its forks, data and rows, and refused while it
    runs or a fork is active. A root that still has a checkout is refused.

    **Commits only in the fork.** `drop` protects every commit the fork's own refs reach. A commit
    is only in the fork when one of the fork's local branches, tags, stash entries or its detached
    `HEAD` reaches it, and:

    - none of the fork's remote-tracking refs reaches it, so pushed work is safe; and
    - no ref, stash entry or `HEAD` of the parent checkout reaches it. Other worktrees' `HEAD`s do
      not count, so a fork's detached `HEAD` is not kept by its own worktree. A fork of a linked
      worktree gets a `.git` of its own: it copies the repository and never shares it, so a branch the
      fork made is fork-only.

    A fork with no `.git` of its own holds no commit, so `drop` never refuses it for commits. A fork
    that an older build made from a subfolder project has no `.git` of its own inside another work tree, so it has no status of its
    own: `drop` refuses it as `fork-state-unverified` until you check it by hand, and `-f` drops it. When
    `git` cannot answer for the fork or its parent, `drop` refuses with `fork-commits-unverified`
    and does not guess.

    When a fork holds such commits, `drop` refuses with `fork-only-commits`, names each holder (a
    `branch`, `tag`, `stash@{n}` or `detached HEAD`) and its commit count on one line, and prints one
    `next:` git command. That command stores each holder in the parent under a new name: a branch as
    `slipfork/<fork>/<branch>`, the detached `HEAD` as `slipfork/<fork>/detached`, a stash entry as
    `slipfork/<fork>/stash-<n>`, and a tag as `refs/tags/slipfork/<fork>/<tag>`. It never moves a
    parent ref, so a name the parent already uses gets a `-2` suffix. Run it, then run
    `slipfork drop <fork>` again:

    ```console
    $ slipfork drop feat
    error: fork `feat` has commits that exist only in it: branch feat (1 commit)
    next: git -C '/home/me/app' fetch --no-tags '/home/me/app/.forks/feat' 'refs/heads/feat:refs/heads/slipfork/feat/feat'
    $ git -C '/home/me/app' fetch --no-tags '/home/me/app/.forks/feat' 'refs/heads/feat:refs/heads/slipfork/feat/feat'
    $ slipfork drop feat
    ✓ Dropped feat (88ms)
    ```

    `-f` discards those commits too, and nothing stores them first.

### Owned files: `fork --as`

A fork can change any file that has no owner in `CODEOWNERS`. An owned file is read-only in the fork, unless you give the fork that owner's identity when you create it.

```text
# .github/CODEOWNERS
/.github/     @xowap
/.opencode/   @xowap
/Forkfile     @xowap @acme/platform
```

```console
$ slipfork fork update-agents --as @xowap,@acme/platform
```

`--as` takes a comma-separated list, or repeats: `--as @xowap --as @acme/platform` is the same list. Write each identity as `CODEOWNERS` does, as `@user`, `@org/team` or an email. Case does not matter.

- **Any one owner is enough.** With the `Forkfile` above, `--as @xowap` and `--as @acme/platform` each unlock it.
- **A team is its own label.** `@xowap` does not include `@acme/platform`, and Slipfork never asks GitHub who is in a team.
- **An identity is a permission, not a login.** Anyone who can run `slipfork fork` on the host can give one, so it tells a reviewer who owns a path; it does not prove who is acting.
- **It is fixed at creation.** The `CODEOWNERS` rules and identities are frozen when the fork is made. Editing `CODEOWNERS` in the fork changes nothing, and a fork of a fork starts with no identities.
- **The main world is not affected.** These rules apply only to forks.

`CODEOWNERS` is read the way GitHub reads it: `.github/`, then the root, then `docs/`, first file found. The last matching line wins, and a path no line owns stays writable.

#### What is read-only in a fork

An owned file or folder refuses writes, renames, deletes and new files in the fork's pods. A folder is locked as a whole only when every file in it is owned, and a new file in it would be too; otherwise each owned file in it is locked on its own.

Two things are locked without being listed:

- **`.git`** is always read-only inside the fork's world, so `git commit` there fails. Run git on the host, where it works.
- **`CODEOWNERS`** is locked unless the fork holds the identity that owns it. When no line owns it, it is locked in every fork.

A folder that `CODEOWNERS` owns but the project does not have yet, such as `.opencode/`, is created empty and then locked.

`fork` warns on stderr when an identity owns nothing in `CODEOWNERS`, when a `CODEOWNERS` line is invalid and skipped, and when a wildcard line does not fit in the 1000 files a fork can lock one by one.

`status` and `ps` show a fork's identities in grey after its lineage, as `as @xowap, @acme/platform`. `status --json` always carries `"identities": []` on a fork, even when the list is empty.

#### Leave `/src/` unowned

!!! warning "`* @team` locks the whole project"
    A `*` line with an owner makes everything read-only in a fork. Many dev servers write a cache at the project root, so they will not start there. Leave the folders that forks work in on a later line, without an owner:

    ```text
    *          @acme/team   # everything owned: read-only in a fork
    /src/                   # no owner on a later line: forks may change it
    /tests/
    ```

#### Limits

Each limit below is a case the locks do not cover.

| Limit | What happens |
| :--- | :--- |
| Host tools (`git`, editors) run as you | They can write any file you can; the lock stops a pod, not you |
| An owned file that does not exist yet, or a new file that only a wildcard line owns | A pod can create it. The next `slipfork up` or `slipfork restart` locks it |
| A fork locks at most 1000 files one by one, in total | Wildcard lines count in `CODEOWNERS` order. A line that does not fit in what is left locks none of its single files, and `fork` warns. A folder locked as a whole does not count, so prefer owning folders |
| An owned symbolic link | The link itself is locked. A write through it follows the rule of the file it leads to |
| Files inside a submodule | A submodule is locked as a whole when its folder is owned; a line that owns only some of its files locks none of them |
| A dangling directory link in the middle of a path | `slipfork owners` does not refuse it; a dangling link as the last part of the path is refused |
| Edits inside a submodule's work tree | `slipfork owners` does not see them. A submodule owned as a whole stays locked in pods |
| A folder that holds a locked path, and some other folders pods use, is a mount of its own | A hard link or a plain rename across its edge fails with `EXDEV`; `mv` and `cp` still work |
| A folder, or the whole project, that becomes fully owned while the fork runs | It is locked as a whole only after `slipfork down`, then `slipfork up`. Until then a pod can create a new file in it. `slipfork owners` refuses that file, but only when it is run; no host git command runs the check |
| A repository nested inside the checkout | The `.git` lock does not cover it; only the fork's own `.git` and each submodule's `.git` file are locked |
| A live `up` or `restart` | It adds locks only. `slipfork down`, then `slipfork up` drops one |
| A fork that an older Slipfork started and that still runs | Nothing in it is locked, and `up` and `restart` warn. `slipfork down`, then `slipfork up` locks it |
| The host replaces a locked file, for example with `git switch` | The lock is bound again in running pods. For up to about 200 ms before that, a pod can write the new file |
| Identities are names, not logins | The lock is not access control on the host |

### `slipfork owners`: may this fork change it?

`slipfork owners [PATH]...` answers from the fork's frozen owner record, the rules its locks use. With no `PATH` it checks everything the fork changed: uncommitted and new files, and the commits its `HEAD`, branches and tags hold since the fork's first commit, minus what the parent and the remote-tracking refs reach.

```console
$ slipfork owners Forkfile src/a.py
✗ Forkfile  owned by @xowap or @acme/platform  refused
✓ src/a.py  no owner
error: this fork may not change Forkfile: it is owned by @xowap or @acme/platform
  next: stop here; only the person who made this fork can allow it, by running `slipfork fork <new-name> --as @xowap` themselves
```

It exits `1` when a path is refused and `0` otherwise. Outside a fork every path is allowed. A path is judged where it sits and where a symbolic link leads, and one that ends outside the checkout is refused. A folder is refused when an owned file lies beneath it. A dangling link is refused, since what it points to is unknown. `--json` prints `{"fork","identities","paths":[{"path","owners","writable"}]}`, and a refusal is `{"error":{"code":"owned-path","message","next"}}`.

!!! note "It runs only when called"
    `slipfork owners` checks what you ask it to. No host `git` command runs it, so a commit you make on the host is not refused by it. Call it before a commit or push if you want the check.

#### A locked file in a failed step

A failed setup, hook or `exec` whose output says `Read-only file system` or `resource busy` for a locked file names the owner the fork lacks. A setup or hook prints those lines under its `✗` row, and an `exec` prints them on stderr:

```text
✗ setup web failed (exit 240)
  pnpm-lock.yaml belongs to @acme/platform, and this fork does not have that identity
  next: stop here; only the person who made this fork can allow it, by running `slipfork fork <new-name> --as @acme/platform` themselves
```

A path the fork may change gets no line, and a path the output names outside the checkout gets none. The lines are plain text in every mode, and `exec --json` prints no owner hint.

### `gc`: sweep gone checkouts

`gc` deletes the stopped worlds whose checkout is gone, then clears the image nodes no running world uses. It also finishes a fork that a crashed `drop` left `deleting`. It deletes the gone-checkout worlds it can and lists each world it keeps under `kept`, with its reason.

Preview first, then run it:

```bash
slipfork gc --dry-run    # list what would go; changes nothing
slipfork gc              # delete it
```

The output blocks below are plain text captured from the shipped binary. A dry run lists worlds, then image nodes, then `cold` and `kept`:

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
```

!!! warning "`gc` deletes data and never asks"

    Run `slipfork gc --dry-run` first. `gc` never prompts, on a terminal or not, so the dry run is the only check before it deletes.

**Worlds.** `gc` deletes a stopped world whose checkout is gone, with its pods, data and ledger rows, under the same refusals as `drop`. A world with a checkout is never a candidate, so `gc` never discards uncommitted work and has no `-f`.

**Kept.** Each world `gc` leaves alone is listed under `kept` with one of these reasons:

| Reason | Kept because |
| :--- | :--- |
| `running` | The world is up |
| `fork-active` | A root has an active fork |
| `fork-checkout` | A fork's checkout still exists |
| `fork-outside-root` | A fork's checkout sits outside its gone root |
| `store-unusable` | The store is not Btrfs, is unreadable, or its disk is unmounted |
| `dirty-fork` | A fork a crashed `drop` left `deleting` has uncommitted changes |
| `fork-only-commits` | A fork a crashed `drop` left `deleting` holds commits that exist only in it |
| `fork-commits-unverified` | `git` could not answer for a fork a crashed `drop` left `deleting`, or for its parent |
| `fork-state-unverified` | `drop` cannot read a fork with no `.git` of its own inside another work tree; check its path by hand, then `slipfork drop <fork> -f` |

A `store-unusable` row also prints its cause line and one `next:` line under it, naming the store and `slipfork gc` as the retry.

**Image nodes.** After the worlds, `gc` clears every cached image node that no running world uses, with no grace period. A dry run names the first 20 nodes and then prints `… and N more`; the dry run above has 10 nodes, so that line does not appear in it.

!!! info "A stopped world with a checkout restarts cold"

    When `gc` clears image nodes, every stopped world that keeps its checkout is listed under `cold`. Its next `slipfork up` rebuilds what it needs.

While the image cache is locked or a boot is in flight, `gc` skips the node sweep, names the reason in `nodes_skipped_reason`, and still deletes the worlds. Run `slipfork gc` again once the boot ends.

**A real run** streams one phase row per step, `worlds` then `nodes`, then prints the `kept` lines and a verdict. It does not repeat the lists of worlds and nodes; those are the dry-run preview.

```text
$ slipfork gc
✓ [1/2] worlds  gone checkouts  done  2 deleted  17ms
✓ [2/2] nodes   image cache     done  10 cleared  160ms
• kept (2)
  ● sf7c7c2d7bb  fork-active
  ● sf7c7c2d7bk  running
✓ Collected 2 worlds and 10 image nodes
```

A second run with nothing left to collect prints `✓ Nothing to collect`, with its `kept` lines above it:

```text
$ slipfork gc
✓ [1/2] worlds  gone checkouts  done  0 deleted  <1ms
✓ [2/2] nodes   image cache     done  0 cleared  1ms
• kept (2)
  ● sf7c7c2d7bb  fork-active
  ● sf7c7c2d7bk  running
✓ Nothing to collect
```

**Failures.** If a deletion fails midway, the first line names the world that failed, and the `next:` line names `slipfork gc` as the retry. Rows whose data was not destroyed stay, and the exit code is `1`.

**JSON.** `--json` prints the reply as one compact line with alphabetical keys and no ANSI. `dry_run` tells a dry run from a real run:

- `dry_run`: `true` for a dry run.
- `worlds`: `{checkout, forks, kind, world}`; `kind` is `root` or `fork`, and `forks` is a count.
- `nodes`: `{key, kind}`.
- `cold`: `{checkout, kind, world}`.
- `kept`: `{reason, world}`; a `store-unusable` entry also has `detail` (its cause line) and `next` (its remedy).
- `nodes_skipped`: `true` when the node sweep was skipped.
- `nodes_skipped_reason`: a string, or `null`.
- `elapsed_ms`: the run's duration in milliseconds.

A dry run's JSON carries the lists that would go:

```text
$ slipfork gc --dry-run --json
{"cold":[{"checkout":"/var/lib/slipfork/sfffb02-7c7c2d7b/work/sf7c7c2d7bs","kind":"root","world":"sf7c7c2d7bs"}],"dry_run":true,"elapsed_ms":13,"kept":[{"reason":"fork-active","world":"sf7c7c2d7bb"},{"reason":"running","world":"sf7c7c2d7bk"}],"nodes":[{"key":"1d72e530fd7b986db2648ed3470a06d7e1d78a08d2527b804c5b43e35ce28a45","kind":"step"},{"key":"1ef35df47e5d9eaea645c8bee1ca660a382bffd29afdeb157210c44f4ae6c160","kind":"step"},{"key":"2b9e0b5913d5a517c4830a20346c70a687f7aa431c60060bc0444fde24fd8454","kind":"image"},{"key":"64f7b05c27a867464bb119a0a94188e527c0ad4719c5a0e0c68cc72d31daaeb0","kind":"step"},{"key":"786a5f9cfcd1e5b81fb1de8c179694663529b59a5398fc4982922ec80781cffe","kind":"step"},{"key":"a736db90711dd58dc3b1420151c131ddf9a8a1315208a760fc77bbd654fab982","kind":"image"},{"key":"a9b0900c06d55eda2120ad70a9e605479482e73e1d896e845f1467c3ae3b968c","kind":"step"},{"key":"b788b53e9fb6a3598e578d6720bf04ea19569783a98a778398b316c23eb4cbf6","kind":"image"},{"key":"d432aa175754573fa7218771639df08272ea9d8ff7fd076598ac0743296b271b","kind":"image"},{"key":"da828d92ad86c0b487426f5f8863f342b10d4f508b0ffd19dbee564b66b35356","kind":"image"}],"nodes_skipped":false,"nodes_skipped_reason":null,"worlds":[{"checkout":"/var/lib/slipfork/sfffb02-7c7c2d7b/work/sf7c7c2d7bg","forks":0,"kind":"root","world":"sf7c7c2d7bg"},{"checkout":"/var/lib/slipfork/sfffb02-7c7c2d7b/work/sf7c7c2d7bk/.forks/spare","forks":0,"kind":"fork","world":"spare"}]}
```

The real run in the capture returns empty `worlds`, `nodes` and `cold` lists:

```text
$ slipfork gc --json
{"cold":[],"dry_run":false,"elapsed_ms":11,"kept":[{"reason":"fork-active","world":"sf7c7c2d7bb"},{"reason":"running","world":"sf7c7c2d7bk"}],"nodes":[],"nodes_skipped":false,"nodes_skipped_reason":null,"worlds":[]}
```

A failure prints `{"error":{code,message,next}}` instead of the reply.

**Exit codes.**

- `0`: success, including a run that kept worlds.
- `1`: a deletion failed.
- `2`: a bad flag.

**Help.** `slipfork gc --help` prints:

```text
Delete stopped gone-checkout worlds and unused image nodes

Usage: slipfork gc [OPTIONS]

Options:
      --dry-run  List what would be deleted and change nothing
  -v, --verbose  Add supervisor pid and resource detail to status rows
      --json     Emit machine-readable JSON with zero ANSI
  -h, --help     Print help
```

`NO_COLOR`, `TERM=dumb` and pipes print zero escape codes from Slipfork's own rows. A piped `exec` (no terminal, `--json` off) passes the child's own bytes through unchanged.

### Look around

| Verb | What it does |
| :--- | :--- |
| `slipfork status` | Every world as one tree; bare `slipfork` is the same verb |
| `slipfork ps` | The same tree for the project's world or fork |
| `slipfork open` | Open the world or service URL; prints it when headless |
| `slipfork doctor` | Five plain-English rows: Storage, Containers, Daemon, Domains, Process limits; Storage checks this folder and lists the Btrfs mounts you could use |
| `slipfork logs` | Merged service logs, or one recorded step run |

```text
slipfork status
slipfork ps
slipfork open [SERVICE]
slipfork doctor
slipfork logs [-f] [-a] [-t] [--since <TIME>] [--until <TIME>] [--last <N>] [TARGETS]...
slipfork logs -r [<id>|last|failed]
slipfork logs --runs
```

`logs -a` adds the postgres, valkey and s3 resource pods, and several targets merge in time order.
Bare `logs -r` replays the latest failed run, and `--runs` lists the whole catalog.

`--last <N>` shows only the last N rendered lines of the merged output. With `-f` it defaults to 20 when you do not pass it.

`logs -f` follows through a reboot: an `up` that reboots the world prints one `── world <name> is rebooting; reattaching ──` line, then continues with the new boot's rows. `down` ends the follow with `── world <name> stopped ──` and exit `0`; a reboot that fails ends it with the world's `next:` step.

### Run things inside

| Verb | What it does |
| :--- | :--- |
| `slipfork shell` | Real PTY on one target: `bash`/`sh`, `psql`, or `valkey-cli` |
| `slipfork exec` | Run a command inside a service or a one-off pod; exit code forwarded |

```text
slipfork shell [TARGET]
slipfork exec [-i|--no-interactive] [TARGET] -- <CMD>...
```

`TARGET` is optional for `exec` and `shell`. Without it, the folder you run them in picks the image; the [exec rule](#run-things-inside) says which. If the `exec` client is killed or interrupted before its command ends, the command and every process still descended from it are killed in the world within a few seconds (one that detached before the cancel may survive), and the service and the world keep running.

```console
$ slipfork exec api -- uv run ipython      # interactive REPL on a real PTY
$ echo piped | slipfork exec api -- cat    # piped stdin still streams
$ slipfork exec web -- uv sync             # web crashed at start: one grey line, then a fresh pod
$ cd notes/api && slipfork exec -- uv add 'psycopg[binary]'   # the cwd picks the image
```

??? note "`exec` without a target uses the folder you run it in"

    The longest `image <id> <dir>` build context that holds your current folder picks the image, and a folder beneath it counts. An image with one service enters that service, and an image with no service runs the command in a one-off pod of that image.

    In the tutorial's `notes/` project the `api` image's context is `notes/api`, so run `exec` there: from `notes/` itself no context holds the folder, and the command refuses.

    Several services, a tie between images, or a folder no context holds refuse with one line and one `next:` remedy:

    ```text
    error: image `multi` declares several services, so this folder names none
    next: run `slipfork exec <service> -- …` with one of: one, two

    error: several images share the build context of this folder
    next: run `slipfork exec <image> -- …` with one of: left, right

    error: no image's build context holds the project root
    next: run `slipfork exec <target> -- …` with one of: api, app
    ```

??? note "`exec` and the terminal"

    `slipfork exec` allocates a real kernel PTY whenever stdin and stdout are terminals and `--json`
    is off, so `ipython`, `bash`, and `psql` keep their prompts, colours, and line editing.

    `-i` requires both terminals and fails closed without them, while `--no-interactive` keeps a plain
    pipe so prompts see immediate EOF. The relay forwards the child's own escapes untouched; only
    Slipfork's own output obeys `NO_COLOR`.

??? note "`exec` on a service that is not running"

    A service that is not running (failed, crashed, or stopped), or an image id, still runs the
    command. Slipfork starts a fresh one-off pod from the target's image, with the service's env, the
    dev mount, its workdir and the world's `/opt/slipfork/venv`.

    It prints one grey line first and stops the pod when the command exits; if it cannot remove the pod,
    a warning names `slipfork down`. The service's state never changes, so `slipfork ps` still shows
    `web failed` afterwards.

    `slipfork exec web` without `--` names `slipfork shell web`, and a world that is down names
    `slipfork up`.

### Variables, features and secrets

| Verb | What it does |
| :--- | :--- |
| `slipfork env` | Resolved runtime variables, secrets redacted |
| `slipfork features` | This world's features, or persisted edits |
| `slipfork secret` | Manage local offline secrets as `COMPONENT.KEY` |

```text
slipfork env [COMPONENT] [--reveal] [-F FEATURES] [--no-default-features]
slipfork features [CHANGES]... [-F FEATURES] [--no-default-features]
slipfork secret list
slipfork secret set <COMPONENT.KEY>
slipfork secret unset <COMPONENT.KEY>
```

`env --reveal` needs an interactive terminal, and `secret set` reads one value from stdin.
`features` edits are `+mail`, `-dev`, `enable <f>`, `disable <f>` and `reset`.

`dev` is built in, so a normal boot bind-mounts your checkout at `/project` for live reload. Drop it
for the production shape — no bind, no dev-only services, and each image runs its own `CMD`:

```console
$ slipfork fork prod-check -F -dev
✓ prod-check (4.1s) -> http://prod-check--acme-shop.localhost
```

`-F` also accepts comma lists and `+`/`-` edits (`-F mail,dev`, `-F +mail`, `-F -mail`), and
`--no-default-features` starts from an empty base. `slipfork up` and `fork` persist the result in
`.slipfork/features.json`; `slipfork env` evaluates without writing.

### Registry and Forkfile tools

| Verb | What it does |
| :--- | :--- |
| `slipfork docker` | Registry credentials, cached refs, native pulls and builds |
| `slipfork fmt` | Format a Forkfile in place |
| `slipfork migrate` | Convert a legacy `snow.yml` into a Forkfile |

```text
slipfork docker login [HOST] --username <USERNAME> [--password-stdin]
slipfork docker logout [HOST]
slipfork docker list
slipfork docker images
slipfork docker pull <REFERENCE>
slipfork docker build <COMPONENT> [--target <STAGE>] [--no-cache]
slipfork fmt [PATH] [--check]
slipfork migrate [PATH] [--write] [--force]
```

`docker` is never a Docker daemon; see [the registry verbs](#docker-compatible-registry-verbs).
`fmt --check` only reports and exits `1` when the file is not formatted.

`migrate` prints the Forkfile unless `--write` saves it next to `PATH`, and `--force` overwrites an
existing one.

### The tool itself

| Verb | What it does |
| :--- | :--- |
| `slipfork completions` | Print bash, zsh or fish completions |
| `slipfork help` | Print the overview, or one verb's help |
| `slipfork version` | Print the version |

```text
slipfork completions <SHELL>
slipfork help [COMMAND]
slipfork version
```

`up` keeps Slipfork's directories out of `git status`. When the project is inside a git work tree,
the boot adds `/.slipfork/` and `/.forks/` to the repository's exclude file.

The exclude file is `.git/info/exclude`, or the shared one for a linked worktree. The boot adds only
the lines that are missing, and skips any directory your ignore rules already cover.

Slipfork never edits `.gitignore`, and outside git it does nothing.

!!! note "An exclude file that cannot be written"

    The boot still succeeds. It prints one note that names the file and the remedy, on the human boot only; `--json` does not print it.

`drop` removes the project's `.forks/` directory after the last fork is gone. A `.forks/` that
still holds a fork, or any other entry, stays where it is.

## Docker-compatible registry verbs

`slipfork docker` is a Docker-shaped CLI over the native OCI engine, not a Docker daemon: there is
no `dockerd`, no Docker socket, and no second build pipeline. Pulls and builds stream from the same
per-user daemon as `up`, sharing its sealed cache, step keys, and injected credentials; when the
daemon is not installed the command auto-spawns an ephemeral one and prints the tarball hint.
`login`, `logout`, `list`, and `images` stay in-process.

```console
$ printf '%s\n' "$GH_TOKEN" | slipfork docker login ghcr.io --username octo --password-stdin
✓ Logged in to ghcr.io as octo

$ slipfork docker pull postgres:18
[1/1] from postgres:18 ✓ (41ms)
✓ Pulled postgres:18 sha256:… sealed

$ slipfork docker build backend --target runtime
[1/6] from python:3.14-slim ✓ (41ms)
[2/6] env  PYTHONUNBUFFERED=1 ✓ (1ms)
…
✓ Built backend sha256:… (5 hits, 0 misses)
```

Credentials live in `~/.config/slipfork/registries.json` with mode `0600`; Docker's
`~/.docker/config.json` is a read-only per-host fallback that is never rewritten. `login` verifies
the password before storing it, `list` prints only `HOST USERNAME`, and every verb accepts
`--json` with zero ANSI.

Both `docker pull --json` and `docker build --json` stream NDJSON step frames and finish with one
object.

??? note "What the `Built` digest is"

    `Built` prints a local image id, not a registry manifest digest. A real `sha256:` manifest digest
    appears only when the build is a pure pulled base.

## Naming a world, fork or service

`up` and `down` take an optional positional target; `restart` takes one target and an optional
`-s/--service`. Resolution runs in this order:

1. For `restart` only, a declared or live service id in the project's live world.
2. `<project>/.forks/<TARGET>`, when that checkout exists on disk.
3. A registered world or fork: exact project match, then a unique registry name.

A live service id wins a name collision for `restart`; `up` and `down` never consider services.

`-s/--service` always names a service, never a world. A bare `restart` target that matches a service
in the project's live world restarts that service; anything else resolves as a world or fork.
With no target, `restart` restarts every service in the project's world.

```console
$ slipfork down feat-auth
✓ Stopped feat-auth (1.2s)

$ slipfork restart web
✓ Restarted web

$ slipfork restart feat-auth -s worker
✓ Restarted worker

$ slipfork restart acme-shop
✓ Restarted acme-shop (4 pods)
```

`up` reads and compiles the `Forkfile` of the project, the nearest folder at or above the working directory that holds one, or of a `<project>/.forks/<name>` checkout before
it contacts the daemon, so an invalid file fails in one line without booting or stopping anything. A
registered world or fork is resolved through the daemon's `ps` first.

!!! warning "Service or world?"

    `slipfork restart -s worker` is unambiguous and always restarts the service. Use the positional
    form for a world or fork: `slipfork restart feat-auth`.

## Honest status rows

`ps` and `status` never invent pods. A stopped fork that is still on disk keeps its grey `○` row, with its declared postgres and each `database` under it, and stays directly usable with `up` and `drop`:

```console
$ slipfork ps
● acme-shop  ~/projects/acme-shop
  ├─ http://acme-shop.localhost
  │  └─ /api  ->  web  running
  └─ support
     └─ postgres 18  pg  running
        └─ app_db

○ feat-auth  ~/projects/acme-shop/.forks/feat-auth  stopped  ← acme-shop
  └─ support
     └─ postgres 18  pg  stopped
        └─ app_db
```

A registered world whose checkout vanished names the one real problem instead of showing fake
orphans. An uncompilable or missing `Forkfile` does the same while live pods stay `running`:

```console
! checkout missing — run `slipfork drop feat-auth`, or run `slipfork gc` to delete the gone-checkout worlds it can (preview with `--dry-run`)
! Forkfile:3:7: image `api` has no folder `./api`
  next: create ./api, or name the folder: image api <dir> {
```

The `!` row names `slipfork drop` for that one world and `slipfork gc` for the gone-checkout worlds it can delete. `gc` keeps the worlds it cannot delete and lists each one under `kept`; it deletes data and never asks, so preview it with `--dry-run` first.

`orphaned` (yellow) appears only after a successful recompile that no longer declares a live pod,
and the next `up` clears it. A stopped fork row works with `slipfork up feat-auth` or
`slipfork drop feat-auth`.

To delete the gone-checkout worlds `gc` can, preview with `slipfork gc --dry-run`, then run
`slipfork gc`. It keeps the worlds it cannot delete and lists each one under `kept`, so read the dry run first.

Stopping the root world never hides its forks: the root row gets a grey `○`
(`○ acme-shop  ~/projects/acme-shop  stopped`), every stopped `.forks/*` sibling prints the same
row, and every running fork keeps its `●` header.

Inside `~/projects/acme-shop/.forks/<fork>`, `ps` scopes strictly to that one fork, running or stopped.

## Visual hierarchy

Green marks `running`, `ready`, `built`, `pulled`, `cached` and `up to date`; yellow marks
`starting`, `stopped` and `orphaned`; grey marks `deleting`, a fork a crashed `drop` left;
red marks `failed`. URLs are bold cyan and underlined, copyable `next:` commands are cyan, and
paths, the `○` of a stopped fork and secondary prose stay grey.

Columns size to the longest id, so a long target never shears the tree.

## Boot progress

Each task prints one `[i/n]` row when it settles. A task that streams output first prints one `→` header row when its first output line arrives, then its `│`/`┃` lines, then its settled row.

`│` marks stdout and `┃` marks stderr. On a colour terminal a live `apt`-style bar holds the bottom row while a step runs.

A pipe or `NO_COLOR` terminal gets the same rows as plain lines, with no bar. Pod output after boot stays in the world log, which `slipfork logs` reads.

```console
$ slipfork up
✓ [1/4] image     api      cached  13ms
✓ [2/4] resource  pg       ready  768ms
→ [3/4] setup     uv sync  running
  ┃ Resolved 15 packages in 4ms
  ┃ Checked 15 packages in 0.64ms
✓ [3/4] setup     uv sync  ready  1.2s
→ [4/4] start     web      running  @uv run uvicorn app:api --host 0.0.0.0 --port 8000
  ┃ INFO:     Started server process [1]
  ┃ INFO:     Waiting for application startup.
  ┃ INFO:     Application startup complete.
  ┃ INFO:     Uvicorn running on http://0.0.0.0:8000 (Press CTRL+C to quit)
✓ [4/4] start     web      ready  @uv run uvicorn app:api --host 0.0.0.0 --port 8000  2.8s
✓ Ready -> http://notes.localhost
```

A successful run ends at `✓ Ready`; there is no trailing reminder. A cache hit says `cached`, never
`pulled` or `built`. A failure keeps its red row, prints exactly one catalog-derived `next:` replay
command, and leaves the captured output readable for inspection:

```console
✗ [1/1] image  api  failed at 5/7  <1ms
  ✗ 5/7 run  apt-get update
✗ RUN api failed (exit 1)
  next: slipfork logs -r 5be421
```

A step that never opened a capture (an image whose run target is unreadable) prints its own remedy
instead of a log command that resolves nowhere.

!!! info "`doctor` leads with a verdict"

    Five rows: Storage, Containers, Daemon, Domains, Process limits. A clean host prints `✓ Ready`; otherwise
    the first line counts issues and each failing row carries its own `next:` command. A `⚠` row warns about
    a host near a task, process or open-file limit and still exits `0`; only a `✗` row counts toward the issues. `--json` adds
    `warn` to every check and `limits` to the `Process limits` entry.

    Storage judges the folder you run it in; the `Btrfs mounts:` line lists the Btrfs mounts you can write to, and skips read-only, container and `/snap` mounts, so `cd` into one when this folder is not on Btrfs. A `⚠ Storage` row means this folder is not on Btrfs but a writable Btrfs mount exists: the verdict is `⚠ Ready, but not in this folder` and still exits `0`. A `✗ Storage` row reading `not usable` means the project's store cannot be prepared, and its `next:` names the fix.

## Shells and logs

`slipfork shell [TARGET]` opens an interactive program on one declared target, and Slipfork picks the
program from the declared kind. Without a target, the folder you run it in picks the image, by the
[same rule as `exec`](#run-things-inside):

```console
$ cd notes/api && slipfork shell   # the api image's folder: attaches to its one service
```

A folder that no build context holds refuses with one line and one `next:` remedy. This is the real
refusal for a Forkfile whose only image is `app` in `backend/`, run from the project root:

```console
$ slipfork shell
error: no image's build context holds the project root
next: run `slipfork shell <target>` with one of: api, app
```

A folder whose image declares several services, or one that two images share, refuses the same way
and names the services or images to pick from. A folder never names a database or cache, so
`pg`, `app_db` and `cache` still take their names.

Pods run as your own uid/gid with a writable `HOME=/home/slipfork` (a declared non-`/root` `HOME`
wins), so `uv`, `pnpm`, `git`, and shell history work without an image `ENV HOME`:

| Target | Opens |
| :--- | :--- |
| `service` or `image` (`api`) | Real PTY `bash` when the rootfs has it (prompt `(<world>:<api>) \w$ `), else `sh` |
| `postgres` or `database` (`pg`, `app_db`) | `psql` inside the database pod; piped input uses `psql -X -q -v ON_ERROR_STOP=1` |
| `valkey` (`cache`) | `valkey-cli` inside the cache pod |
| `s3` bucket (`uploads`) | Refused: a bucket is not a shell |

```console
$ slipfork shell pg        # opens psql inside the pg pod
$ echo 'select current_database()' | slipfork shell app_db   # a piped query runs and exits
```

Refusals are one line plus one remedy on stderr:

```console
$ slipfork shell uploads
✗ 'uploads' is an s3 bucket, not a shell
next: slipfork shell api, pg, cache
```

`slipfork logs <image>` reads an image build log, including after a failed cold `up`, and
`slipfork logs -f api worker` follows and merges several targets. Every executed step also lands in
one run catalog, so a lost id is never lost output:

```console
$ slipfork logs app              # replays the failed image build
$ slipfork logs -r                # bare: the newest failed step run
$ slipfork logs -r last           # the newest recorded step run
$ slipfork logs --runs           # lists every recorded step run with its id
```

`logs <target>` resolves a live pod first, then the newest catalog record whose target is that id
(an image id, a hook, or a service), then the recorded run. Bare `logs -r` means `failed`; write
`-r=<id>` next to a target (`slipfork logs -r=5be421 api`). `logs -r <id>|last|failed` and `--runs`
read the same catalog, and all of it survives `down`: retention keeps the newest 20 successful runs
per world and never prunes a `failed` or crashed one.

The store lives at `<btrfs_mount>/.slipfork-store` on a writable non-`/` mount and
`$XDG_DATA_HOME/slipfork/store` otherwise, so a Btrfs-root host never writes `/.slipfork-store`.
`--since 5m` / `--until 2h` accept `30s`, `5m`, `2h`, `1d` or RFC 3339, and `-t` adds a timestamp
gutter; `--json` lines carry `ts_ms`, while `--runs --json` mirrors
`run_id, kind, target, command, state, started_ms, finished_ms, duration_ms, project, world`.

## Completions

Completions are generated at runtime by `clap_complete` from the same verb tree as `--help`; there
is no checked-in completion file. Adding a positional target changes the script automatically:

```console
$ slipfork completions zsh | grep -- --service
'--service=[Service id to restart; always a service, never a world]:SERVICE:_default' \
```

Install the script the way your shell expects, for example
`slipfork completions zsh > "${fpath[1]}/_slipfork"`.

## Terminal hygiene

| Contract | Behaviour |
| :--- | :--- |
| TTY-aware colour | ANSI only on a real terminal, `NO_COLOR` unset, `TERM` not `dumb` |
| Live status row | On a colour terminal, one row at the bottom, clamped to the terminal width and redrawn on resize |
| Clean scrollback | Each settled `[i/n]` row is one line, and the live row is erased before the verdict |
| `--json` parity | The same fields with zero escapes; failures emit `{"error":{code,message,next}}` |
| Actionable errors | `error: <one sentence>` plus exactly one `next: <command>` |
| Auto-selection | `exec` picks the image's one service, or the image itself when it has none, from the folder's build context, else names the ids; `logs` picks the only candidate, else names the ids; `shell` follows the same folder rule as [`exec`](#run-things-inside) |

```console
$ NO_COLOR=1 slipfork status
$ slipfork up --json
```

Under `--json`, `up` writes every daemon frame as one NDJSON line: `plan`, `started`, `step`, `log`, `finished`, `failed` and `ready`, and `note` only with `-v`.

A successful `up` then ends with one object, `{world, url, elapsed_ms, nodes: [{kind, name, state, duration_ms}], no_cache}`, where `nodes` lists each node that finished or was up to date.

`restart` prints that object without `no_cache` and streams no frames. `fork` streams its frames and ends with `{fork, world, project, url, elapsed_ms, snapshot_ms}`.

## Where next

* [The Forkfile](forkfile.md) — what these commands boot.
* [Tutorial](tutorial.md) — six parts, from a Python API to a production front.
