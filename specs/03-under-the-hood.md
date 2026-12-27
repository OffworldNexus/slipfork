# 03 — How It Works Under the Hood

Slipfork runs your cloud environment locally in a box; CI is the clutch. It boots full-stack worlds and clones live 8-component branches on **Btrfs CoW subvolumes** (`100%` Docker-free) — Slipfork's own fork snapshot typically takes **a few hundred milliseconds** on the 4-vCPU reference VM (median about `230ms`, and it stays in the same order of magnitude as the project grows), while a full cold start of the real FastAPI (`uvicorn --reload`) + SvelteKit (`vite dev`) demo reaches first `200 OK` at a median **`~6-7s`** on the 4-vCPU dev VM (app start-up dominates, not the clone), asserted **`< 15.0s`** on the 4-vCPU dev VM.

<!-- sample output -->
```console
$ slipfork up
✓ Ready -> http://demo.localhost  (4.8s)
$ slipfork fork feat-auth
✓ feat-auth (4.8s) -> http://feat-auth--demo.localhost
```

*Sample transcript above. The CoW clone is measured, not clock-gated: `snapshot_ms` is typically a few hundred milliseconds on the 4-vCPU dev VM (median about `230ms`, one whole-filesystem `syncfs` plus the concurrent snapshot ioctls), and `critical_fork/fork_cost.rs` asserts the fork is a real Btrfs subvolume sharing the parent's extents and that a checkout 128x larger costs at most 10x as much. The end-to-end cold start is a median of `~6-7s` on the 4-vCPU dev VM (observed per-run medians `5.75-11.77s`, dominated by app start-up), with a `< 15.0s` asserted ceiling (1 warm-up + 3 measured samples) on the 4-vCPU dev VM, via `std::time::Instant` in `critical_fork_live`.*

---

## 1. Pure Btrfs Layout, `<world>/.slipfork-lease.json` & Persistent Logs

Everything lives natively on one Btrfs mount — your checkout (`~/projects/demo`) works whether it is a Btrfs subvolume or a plain directory, and the store holds flat sibling subvolumes plus persistent component logs. The store root is `<btrfs_mount>/.slipfork-store` on a writable non-`/` mount, and `$XDG_DATA_HOME/slipfork/store` when the longest mount is `/` or is not writable, so a Btrfs-root host never writes `/.slipfork-store`:

`slipfork up` calls only `ensure_store` and never converts or rewrites your checkout. Before `up` records a new world's store it proves that store usable. A recorded store that is stuck is re-homed onto the store the mount table derives now, in one ledger transaction with one note line, when no family row ever went live, no `worlds/` entry exists, the recorded store is the data-home fallback and is absent or not Btrfs, and the derived store is usable. A checkout that moved away from its row counts as that row when its old checkout is gone. Any other store is never re-homed: a `<mount>/.slipfork-store` whose mount is gone may hold a world's data on an unplugged disk, so `up` refuses it unchanged. A row whose store holds data is never moved and refuses with one `next:`. The daemon reads the mount table on every request, so a Btrfs mount made after it started is seen without a restart. `slipfork fork` snapshots a subvolume checkout with one CoW ioctl and copies a plain checkout's tree instead, with no adoption or conversion step. A project that is a subfolder of another repository (no `.git` of its own) is refused before anything is created.

```text
<btrfs-mount>/
├── home/you/projects/demo/                       # Project subvolume (code + node_modules + .slipfork/)
│   └── .forks/feat-auth/                         # CoW project snapshot (one ioctl)
└── .slipfork-store/
    ├── snapshots/<key>/ + <key>.json             # Sealed content-addressed nodes: bases, Dockerfile steps, PG seeds (§6.5)
    ├── images/{oci,refs,cache-mounts}/           # OCI blobs, remembered tag digests, RUN --mount=type=cache dirs
    ├── logs/<world>/<id>.log                     # Persistent pod/resource/service logs (survives failed up & down)
    ├── logs/<world>/runs/index.jsonl             # One catalog record per executed run (survives failed up & down)
    ├── logs/<world>/runs/<run_id>.log            # That run's captured stdout/stderr (`logs -r <id>`)
    ├── envs/<world>/<image>                      # World-owned uv venv, bound at /opt/slipfork/venv (never the checkout)
    ├── envs/<world>/<image>.node[.<lockdir>]     # World-owned node_modules, overmounted over the checkout's (dev worlds)
    ├── cache/node/{pnpm,npm,yarn,bun}/           # Store-level package-manager stores and caches, bound at /opt/slipfork/cache/node
    ├── pods/<world>/                             # Ephemeral writable pod rootfs clones (deleted on down & drop)
    └── worlds/
        ├── demo/                                 # World subvolume: s3/ + valkey/ + .slipfork-{lease,world-stamp}.json
        ├── demo.pg.pg/                           # Sibling PGDATA subvolume + .slipfork-pg-stamp.json
        ├── feat-auth--demo/                      # CoW snapshot of world subvolume + its lease & world stamp
        └── feat-auth--demo.pg.pg/                # Crash-consistent CoW snapshot of live PGDATA + PG stamp
```

The pod environment is world-owned: every pod of an image binds `<store>/envs/<world>/<image>` read-write at `/opt/slipfork/venv`, with `UV_PROJECT_ENVIRONMENT` pinned there, so no pod ever writes your checkout's `.venv`. A dev world (`features` contains `dev`) binds the checkout and always gets this env, so a plain `uv run` in a dev world writes the env, not the checkout; a non-dev world binds no checkout at all, so no pod there can reach one. Forks CoW-clone `envs/` with their world, and setup re-runs whenever that env is missing, empty, or broken. The host boot log for `up` lives at `<store>/logs/<world>/host.boot.log`, never in the checkout.

The checkout's own `.venv` is masked the same way: in a dev world the pod's env subvolume is also bound at `.venv` inside the live context, wherever the pod shows that context (the overlaid `WORKDIR`, `/project/<context>`, and `/project` for a root context). The mask applies only where the checkout already has a `.venv`: nothing is ever created in the checkout, and a pod never reads the host's incompatible interpreter nor writes its `.venv`. A `.venv` that is a file or symlink makes `up` fail with a `next:` to remove it.

The node env is the same rule for `node_modules`. Each `@pnpm`, `@npm`, `@yarn` or `@bun` install in a dev world syncs into its own `envs/<world>/<image>.node[.<lockdir>]` subvolume, bound read-write in every pod of that image (setup, services, hooks, `exec`, one-offs) at one path per place the live context shows: the overlaid `WORKDIR`, every whole-context `COPY`/`ADD` destination, and `/project/<lockdir>/node_modules` under the checkout.

A root context with `WORKDIR /app` and a nested `COPY . /app/src` gets `/app/<lockdir>/node_modules`, `/app/src/<lockdir>/node_modules` and `/project/<lockdir>/node_modules`. When the stage's last whole-context `COPY` lands outside the `WORKDIR` (for example `COPY . /srv/copy`), that destination gets its own `/srv/copy/<lockdir>/node_modules` the same way.

Each bind sits above the overlay or checkout bind it covers, and every one shares the same world env, so a pod sees its own tree wherever it looks while no pod touches the host's `node_modules`. Node resolution and `node_modules/.bin` need no rewriting. A JS workspace's packages each get their own env, `envs/<world>/<image>.node.<escaped package dir>`, overmounted at `<package>/node_modules` by the same rule, so no pod reads a host `node_modules`, package or root. The rule covers the workspaces of all four managers (`@pnpm`, `@npm`, `@yarn`, `@bun`); the refusals `up` makes before any pod starts are listed under JS workspaces in `specs/01`.

The env's install marker decides whether setup re-runs: `.modules.yaml` for pnpm, `.package-lock.json` for npm, `.yarn-state.yml` or `.yarn-integrity` for yarn. Bun leaves none, so a non-empty directory counts.

A host `pnpm install` is fine, and the next `up` syncs every pod from the lockfile.

Package-manager stores and caches go to `<store>/cache/node`, bound at `/opt/slipfork/cache/node` and pinned by `PNPM_CONFIG_STORE_DIR`, `PNPM_CONFIG_PACKAGE_IMPORT_METHOD=copy`, `npm_config_cache`, `YARN_CACHE_FOLDER` and `BUN_INSTALL_CACHE_DIR`, so no pod's `$HOME` holds a store. An image with a `pnpm install` also gets `npm_config_store_dir` and `npm_config_package_import_method`, which are the names pnpm 10 and older read. A non-dev world binds no checkout and gets no overmount.

A project, world, or `PGDATA` clone is one `BTRFS_IOC_SNAP_CREATE_V2` ioctl (`~0.3ms` on local NVMe, single-digit ms on network block storage, asserted `< 250ms`) — after a one-off direct-TCP PostgreSQL `CHECKPOINT` (`~1–3ms`, Simple Query over `Request::Dial { port: 5432 }` on `<pods>/control.sock`) and one `syncfs(2)` that commits its page-cache writes into the Btrfs tree.

```mermaid
flowchart LR
  Seed["snapshots/SEED_KEY\n(initdb cluster per image digest, RDONLY)"] -.->|"up (one CoW ioctl)"| Pg["worlds/demo.pg.pg\n(+ world_epoch)"]
  Proj["~/projects/demo\n(code + deps + .slipfork/)"] ==>|"fork (one CoW ioctl; plain checkout is copied)"| FProj[".forks/feat-auth"]
  World["worlds/demo\n(s3 + valkey + lease + world stamp)"] ==>|"fork (one CoW ioctl)"| FWorld["worlds/feat-auth--demo"]
  Pg ==>|"fork (CHECKPOINT + syncfs, then CoW)"| FPg["worlds/feat-auth--demo.pg.pg"]
```

!!! info "Epoch-paired stamps, leases, run catalog & persistent logs"
    When a world finishes booting, `__daemon` writes `<world>/.slipfork-lease.json` (`Lease`) while `__supervise` pairs one `world_epoch` across `<world>/.slipfork-world-stamp.json` (`WorldStampStore`) and `worlds/<world>.pg.<id>/.slipfork-pg-stamp.json`, so `fork` reuses image heads and hook effects in `0ms` when epochs match (§6).

    Every executed image pull/build, setup, hook, resource, and service start mints a six-character `run_id` and appends one record (`run_id, kind, target, command, state, started_ms, finished_ms, duration_ms, project, world`) to `<store>/logs/<world>/runs/index.jsonl` **before** the step runs. The step's output lands in `runs/<run_id>.log`, while a live pod also keeps `<store>/logs/<world>/<id>.log`; so `slipfork logs <image>` replays a failed build and `slipfork logs -r <id>|last|failed` replays one record even after a failed cold `up` or `down`.

    Retention keeps the newest 20 successful runs per world and never prunes a `failed` or crashed (`running`) record, so the artifact an operator needs outlives every teardown; `down` deletes only `<runtime_dir>/pods/<world>` and `<store>/pods/<world>/`, and `drop` removes the world's logs.

**Pod user baseline.** Service and build pods run as the image's resolved `USER` — `0:0` (container root) when a Dockerfile declares none — mapped 1:1 onto the invoking host uid/gid inside the world user namespace, so the rootfs stays invoking-uid-owned. Postgres and Valkey pods pass no image identity and instead run as the invoking host uid/gid with a synthetic `slipfork` account; the image's own `/etc/passwd` and `/etc/group` stay authoritative, and a synthetic pair is written only for an explicit image identity that has no passwd entry (for example a numeric `USER`). Root gets Docker's `14`-capability set and any non-root uid gets an empty set.

Unprivileged pods get a writable `0755` `/home/slipfork` inside their CoW rootfs and `HOME=/home/slipfork` in `config.json` whenever the merged image/Forkfile env leaves `HOME` unset, empty, or `/root`; a declared non-`/root` `HOME` always wins and uid `0` keeps `/root`. Images such as `python:3.13-slim` and `node:22-slim` therefore need no `ENV HOME` change for `uv`, `pnpm`, `git`, or `bash` to write caches.

**Pod DNS.** Every pod inherits the world's network namespace and shares its `127.0.0.1`, which is not the host's, so the resolver file bound as `/etc/resolv.conf` always carries a non-loopback `nameserver`; when the host's `/etc/resolv.conf` only lists loopback stubs (`127.0.0.53`) and `/run/systemd/resolve/resolv.conf` holds the real upstream servers, pods bind that upstream file instead. An absent or still-loopback upstream keeps `/etc/resolv.conf` untouched, so pods fail closed rather than resolving through an invented server.

**World egress.** The world's network namespace ships only `lo`, so Slipfork supervises one `slirp4netns` forwarder for the world's whole lifetime: pods get `tap0` on `10.0.2.100/24` with a default route, which is how `uv sync`, `pnpm install`, and any HTTPS call reach PyPI, npm, and the wider internet without Docker. `--disable-host-loopback` keeps the host's `127.0.0.1` unreachable from pods, the forwarder is reaped with the world, and every pod still binds a non-loopback `nameserver` (see **Pod DNS**).

---

## 2. Native Btrfs-Backed Rust S3 (`< 1ms` Boot, Zero Extra Containers)

Slipfork pulls zero external S3 images and runs zero distributed daemons. Detached `__supervise` sends **one typed `Request::ConfigureS3(S3WorldConfig)` frame** over `0600` `control.sock`, and `slipfork-world-init` constructs `S3Server::new(config)` on `127.0.0.1:8333` in `< 1ms`:

| Capability | Exact Contract (`resources/s3/{server.rs,object_ops.rs,listing.rs,policy.rs}`) |
| :--- | :--- |
| `object_ops.rs` | Payload at `<world>/s3/<bucket>/objects/<key>` and atomic sidecar JSON at `<world>/s3/<bucket>/meta/<key>.json` (`content_type`, quoted `etag`, `content_length`, `last_modified`) — plain files cloned instantly on `fork`. |
| `server.rs` | `hyper` `1` (`http1`, `server`) on `127.0.0.1:8333` dispatching path-style (`/<bucket>/<key>`) and the ingress-forwarded `Host: <bucket>.<world>.localhost` `PUT`, `GET`, `HEAD`, `DELETE`, `HeadBucket`, and `?list-type=2`; `cdn <id>` adds no local authority and aliases the bucket host. |
| `listing.rs` | `ListObjectsV2` XML (`prefix`, `delimiter`, `max-keys`, `continuation-token`) sorted lexicographically over Btrfs bucket keys. |
| `policy.rs` | `BucketPolicy` (`Private` \| `PublicRead`) + `SigV4Verifier` (`hmac = "0.12"` `Mac::verify_slice` + `sha2 = "0.10"`, `SecretValue` from `slipfork-forkfile`, `<sha256-hex>` & `UNSIGNED-PAYLOAD`): `Private` denies anonymous `GET` (`403`); `PublicRead` allows anonymous `GET`/`HEAD` (`200`) and denies anonymous `PUT`/`DELETE`/list (`403`). |

---

## 3. Direct-Exec Databases, Parallel Fork Boot DAG & Two-Tier Latency Budget

- **PostgreSQL 18 (`~30–50ms` start, direct `postgres` exec, one `~1–3ms` pre-fork `CHECKPOINT` + `syncfs(2)`):**
  - When `PG_VERSION` already exists in `PGDATA`, `PostgresLauncher` unlinks stale `postmaster.pid`, `postmaster.opts`, and `pg_stat`, mounts `/dev/shm`, and `exec`s the `postgres` binary **directly** by absolute path (never `docker-entrypoint.sh` bash wrappers).
  - Dev flags `-c fsync=off -c synchronous_commit=off -c full_page_writes=off -c wal_level=minimal -c max_wal_senders=0 -c autovacuum=off -c shared_buffers=32MB -c dynamic_shared_memory_type=posix` replay any tail WAL in `< 5ms` while readiness polls `.sock/.s.PGSQL.5432` every **`2ms`**.
  - Before `fork`, `PostgresLauncher` sends `CHECKPOINT;` as a PostgreSQL v3 Simple Query over `Request::Dial { port: 5432 }` (`SCM_RIGHTS`, no `crun exec`/`psql` spawn) and then one `syncfs(2)` commits the flushed `shared_buffers`/`wal_buffers` page-cache writes into the Btrfs tree, so `INSERT`s committed immediately before `fork` survive.
- **Valkey 9 (`~5–15ms` start, direct `valkey-server` exec):** `ValkeyLauncher` `exec`s `valkey-server` directly by absolute path (never `docker-entrypoint.sh`) with `--bind 127.0.0.1 --dir /data --save "" --appendonly yes --appendfsync no` on `<world>/valkey/<id>`, polling `:6379` every **`2ms`**.
- **Leased image heads & verbatim Python commands:** On `fork` with a matching `world_epoch`, the forked world boots straight from the image heads recorded in the snapshotted `<world>/.slipfork-lease.json` (`cached`, `~1ms`, zero reconcile; §6). `@uv run <bin>` execs `/opt/slipfork/venv/bin/<bin>` directly; other `run:` commands run verbatim with uv pointed at the env. Slipfork never injects `uv` flags, so a non-`dev` world writes `uv run --no-sync …` itself.
- **Direct-bin service launch (`@uv run <bin>` / `@pnpm exec <bin>`):** Once the setup node installed dependencies, the launcher resolves `@uv run <bin>` straight to `/opt/slipfork/venv/bin/<bin>` (never `<workdir>/.venv/bin/<bin>`) and `@pnpm exec <bin>` to `<workdir>/node_modules/.bin/<bin>`, which in a dev world is the overmount's own shim under `envs/<world>/<image>.node[.<lockdir>]/.bin/<bin>` (the tree the pod sees; a `node_modules` no overmount covers resolves on the host checkout, exactly as the pod sees it), then `exec`s it, skipping `uv`/corepack wrapper startup on every pod boot. A shim whose shebang interpreter the image does not provide is refused by name, never reported as a missing dynamic library.

```mermaid
flowchart LR
  Img["Image heads: backend / frontend\n(sealed by reconcile; ~1ms leased on fork)"] --> Stamp{"before-start & pre-deploy\nlease effect key current?"}
  Res["Resources: pg (~40ms) + cache (~10ms) + s3 (<1ms)\n(direct binary exec in parallel)"]
  Stamp -->|"yes (up to date, 0ms)"| FastSvc["Services: api / worker / front\n(crun spawn IN PARALLEL with pg & valkey)"]
  Stamp -->|"no (cold up / stale hook)"| GateHook["Run setup / before-start;\npre-deploy awaits pg + valkey + s3 ready"]
  Res --> GateHook --> SlowSvc["Services spawn after migration"]
  FastSvc & SlowSvc & Res --> Ready["World Ready + :80 route swap\n(all resources & services probed ready)"]
```

**Boot-DAG Concurrency & Readiness Rule (`BootScheduler`):**
1. **Stale or missing effect (cold `up`, schema/lockfile edit, or `world_epoch` mismatch):** `@<tool>` setup and `before-start` run after their `image` head resolves, `pre-deploy` awaits `image` + `setup`/`before-start` + **all backing `resource`s (`pg`, `valkey`, `s3`) ready** before running migrations, and `service` container spawn waits for `pre-deploy` completion.
2. **Current effects (`fork` or warm `up` with matching `world_epoch` + effect keys in the lease):** `setup`, `before-start`, and `pre-deploy` verify immediately upon `image` completion (`0ms` `up to date`, **without** waiting on `pg`/`valkey`), and `service` containers spawn **in parallel** alongside `pg` and `valkey` startup — while `:80` ingress activation, `✓ Ready`, and `post-deploy` still await **every** `resource` and `service` readiness probe.

!!! note "Where the seconds go"
    Snapshot, world init and pod spawn stay in the low hundreds of milliseconds; the median is set by `uvicorn --reload` import/transform and `vite dev` first-request SSR inside the app pods. On a warm fork those steps print `cached`/`up to date`, mint no run id, and re-run zero commands.

| `slipfork fork <name>` Stage (Full 8-Component Stack) | Target | Hard Ceiling |
| :--- | :--- | :--- |
| `CHECKPOINT` + `syncfs(2)` on live PG, then parallel Btrfs CoW snapshots (project, world, PG) + git branch switch — reported as `snapshot_ms` | typically a few hundred ms (median `~230ms`) | — (not clock-gated) |
| World `unshare` + `slipfork-world-init` + `ConfigureS3` `:8333` + leased image-head/effect reuse (`cached` `~1ms`) | `15–35ms` | — |
| Parallel `crun` pod boot (direct-exec PG18 `~40ms`, Valkey `~10ms`, services spawning concurrently with `2ms` poll) + `:80` swap | `150–350ms` | — |
| App boot inside the pods: real `uvicorn --reload` import/transform + `vite dev` first-request SSR (external to Slipfork, dominates the total) | `1.5–3.5s` | — |
| **End-to-end (`Command::spawn` -> all 8 components ready + `http://<fork>--<world>.localhost` `200 OK`)** | **median `~6-7s`** | **`< 15.0s` (`15000ms`)** on 4-vCPU dev VM |

---

## 4. Daemon `daemon.sock`, World `control.sock` & Real-PTY `SCM_RIGHTS`

```mermaid
flowchart LR
  CLI["CLI: slipfork shell <target>\n(RawModeGuard + SIGWINCH TIOCSWINSZ)"] <-->|"daemon.sock: shell/exec-pty\n(<- SCM_RIGHTS PTY master fd)"| Daemon["__daemon\nIngressRouter + RPC"]
  Daemon <-->|"control.sock: ExecPty / Dial\n(<- SCM_RIGHTS PTY master or netns fd)"| Init["slipfork-world-init PID 1\ncrun exec --tty --console-socket + :8333 S3"]
```

| Socket (`0600`) | Direction & `SCM_RIGHTS` | Canonical Frames |
| :--- | :--- | :--- |
| `<runtime_dir>/daemon.sock` | CLI / `__ingress` → `__daemon`; `SCM_RIGHTS` passes `:80` client fd (`ingress.accept`, client → daemon) and `/dev/pts/N` master fd (`shell` TTY, daemon → CLI). | Request `{"v":1,"id","method","params"}` → streamed `event` frames (`started`, `log`, `finished`, `up-to-date`, `failed`, `ready`, `stopped`) → final `ok` / `error` (`log` streams `logs -f` / piped `exec`; `BootTui` never prints `log` frames). |
| `<pods_dir>/control.sock` | `__supervise` / `__daemon` → PID 1 `slipfork-world-init`; `SCM_RIGHTS` returns world-netns stream fd on `Dial` and `crun exec --tty --console-socket` PTY master fd on `ExecPty` (init → daemon). | `ConfigureS3(S3WorldConfig)`, `Dial { port }`, `List`, `Shutdown`, `ExecPty` (`"terminal": true`), `Exec` (piped stdio), `Logs` (live tail over `<store>/logs/<world>/<id>.log`; `__daemon` reads `<store>/logs/<world>/<id>.log` directly when `<pods_dir>` is absent). |

### 4.1 Daemon handover: the front door never refuses

`daemon.sock` never refuses a connect during a daemon swap.

**Rule A, every daemon start.** The daemon takes the runtime lock, opens the ledger writer, and binds `daemon.sock` (`0600`) before `converge`. Connections made during converge wait in the listener backlog and are served once the serve loop starts.

**Rule B, handover of a daemon that owns live worlds (SIGTERM path).** The successor overlaps the old daemon instead of replacing it.

```mermaid
sequenceDiagram
  participant Old as daemon (old)
  participant New as daemon --successor
  CLI->>New: start with the daemon.sock inode it observed
  New->>New: take handover lock, bind daemon.sock.PID, rename over daemon.sock
  CLI->>Old: SIGTERM after rename
  New->>New: wait up to 15 s for old runtime lock, converge, serve
```

The successor takes the short `slipfork-handover.lock` and declines quietly unless `daemon.sock` still names the inode its CLI observed. It binds a private `daemon.sock.<pid>` and `rename(2)`s it over `daemon.sock`, so the path names a live listener at every instant.

The successor therefore replaces exactly the inode its CLI saw, so a stale CLI never moves a newer successor's socket. A declined successor's CLI waits for the winner.

Only after the rename does the CLI signal the old daemon. On SIGTERM it stops accepting, serves the connections already queued on its listener, and waits up to 3 s for in-flight connections before it exits.

The successor then waits up to 15 s for the runtime lock, runs converge (adopting the surviving world supervisors), and serves. The same supervisor pids keep answering, and probes through `daemon.sock` keep returning 200.

!!! warning "Not overlapped"
    An empty daemon handed over by its typed `shutdown`, and the packaged unit restart (`systemctl --user restart slipfork`), still replace the daemon one after the other. They get Rule A only, so a connect inside the short exec-to-bind gap can still be refused.

    Measured on a 4-vCPU lab VM running the 0.2.0 build under the systemd user unit. The one-world rows ran with `KillMode=process`, the repo unit's setting; the no-world typed rows and five of the ten no-world restarts ran with the VM's stale unit, `KillMode=control-group`.

    `daemon.sock` was probed every 10 ms, and `:80` with a `GET` for the world's `Host` at the interval in the table. The gap runs from the first refused connect to the first successful `ping` (min / median / max).

    | Case | Restarts | `daemon.sock` gap ms | `:80` resets | `:80` sample interval |
    |---|---|---|---|---|
    | No worlds, `systemctl --user restart slipfork` | 10 | 30 / 40 / 73 | 7 of 10 | ~260 ms (250 ms target) |
    | No worlds, typed `shutdown` then CLI start | 5 | 40 / 50 / 69 | 4 of 5 | ~260 ms (250 ms target) |
    | No worlds, typed `shutdown` then `systemctl --user start` | 5 | 61 / 70 / 94 | 5 of 5 | ~260 ms (250 ms target) |
    | One world, `systemctl --user restart slipfork` | 5 | 31 / 50 / 60 | 4 of 5, failing 56–62 ms | ~60 ms (50 ms target) |
    | One world, restart with a request in flight | 3 | 41 / 50 / 52 | 3 of 3, failing 523–582 ms | ~75 ms (50 ms target) |

    Refused connects were `ENOENT` (no socket file), so they failed at once. A connect made just before the old daemon exited could wait and then be reset.

    With one world running, the supervisor pid was unchanged in all eight restarts. In the in-flight runs, the request got its `200` about 0.5 s after the restart began, and new `:80` requests waited for it and were then reset; a longer request should extend that wait, up to the 3 s drain (not tested).

    Typed `shutdown` with a world running was not measured: the handover uses it only when no world is live, because it stops every world the daemon owns.

!!! warning "A successor that fails after its rename"
    A successor that fails after its rename, such as when converge fails, exits with its own `error:`/`next:` pair and leaves no listener, so connects are refused until the next `slipfork up` starts a daemon.

Proof: the live journey `upgrade_handover_live` probes the world through the front door every 10 ms across a handover. It requires zero refused connects and zero non-200 answers.

---

## 5. Composition Roots, Crate Map & Canonical Ports

Slipfork has **five explicit composition roots** and **zero** ambient OS/env probes in library crates:
1. `crates/slipfork/src/main.rs` (CLI, `__daemon`, `__ingress`) — parses `Cli`, builds `UiMode`, `BootTui` (the one append-only boot narrative over `Pane`), `RawModeGuard`, `DaemonClient`, and `DaemonServer`. `__daemon` opens one `StateDb` + `ForkLedger` (§7) and constructs `BtrfsEngine`, `SnapshotStore`, `OciPuller`, `NativeImageBuilder`, and `Reconciler` per `store_root` (§6).
2. Detached `__supervise` (`crates/slipfork/src/main.rs` child mode) — owns the single boot `tokio::Runtime` and constructs `BootScheduler` (injecting `tokio::runtime::Handle`), `PostgresLauncher`, `ValkeyLauncher`, `BtrfsEngine`, `FileSecretVault`, and `S3WorldConfig`; it receives sealed `WorldHeads` from the daemon, never builds, and writes the world's `Lease`.
3. `crates/slipfork-world/src/bin/world_init/main.rs` (world PID 1) — binds `0600` `control.sock`, serves `ConfigureS3`/`Dial`/`List`/`Shutdown`/`ExecPty`/`Exec`/`Logs`, and hosts `S3Server` on `:8333`.
4. `crates/slipfork-lsp/src/main.rs` — standalone cross-platform stdio language server.
5. `packages/opencode-slipfork/src/index.ts` — OpenCode V2 plugin shelling the `slipfork` binary.

| Crate | Canonical Cohesive Structs / Modules (`<= 500` LOC each) | Port → Adapter |
| :--- | :--- | :--- |
| `slipfork` | `Cli` (`clap` 4.6 + `clap_complete` + `clap_mangen`), `UiMode`, `BootTui` (append-only over `Pane`), `RawModeGuard`, `ReportRenderer`, `StreamRenderer`, `WallZone`, `Table`/`Column`/`ColumnWidths` (`ui/report/`), `Reconciler` (`daemon/reconcile/`), `ConvergeExecutor` (`daemon/lifecycle/converge.rs`), `DaemonClient`, `DaemonServer` | — |
| `slipfork-forkfile` | `ForkfileCompiler`, `SecretValue` (redacted `Debug`, zeroize-on-drop), `BucketPolicy`, `DnsLabel`, `Formatter`, `SnowMigrator` | — |
| `slipfork-world` | `BtrfsEngine`, `StateDb` + `ForkLedger` (`ledger/`), `BuildGraph` + `NodeKey` + `SnapshotStore` + `Lease` (`snapshot/`), `BootScheduler` (`Handle` + `spawn_blocking`), `PostgresLauncher`, `ValkeyLauncher`, `resources/s3/{server.rs,object_ops.rs,listing.rs,policy.rs}`, `WorldSupervisor`, `LockPlan` + `CheckoutView` (§7.7) | `WorldEngine` → `BtrfsEngine` |
| `slipfork-image` | `NativeImageBuilder`, `BuildPlanner`, `OciPuller`, `DockerfileExecutor` | `BaseImageBuilder` → `NativeImageBuilder` |
| `slipfork-ingress` | `IngressRouter`, `HttpRelay` (`httparse` raw byte/WS proxy) | — |
| `slipfork-ospp` | `WsOsppClient`, `FileSecretVault`, `DeviceIdentity`, `DumpReader` | `OsppClient` → `WsOsppClient`, `SecretVault` → `FileSecretVault` |
| `slipfork-vcs` | `GitWorkspace`, `GitExclude` (result type, `exclude.rs`), `CodeOwners` (`owners/`, §7.7) | `VcsWorkspace` (`branch`, `switch`, `dirtiness`, `ensure_excludes`, `privatize_git`, `fork_only_commits`) → `GitWorkspace` |
| `slipfork-lsp` | `LspServer` | — |

The canonical port set is strictly `WorldEngine`, `BaseImageBuilder`, `SecretVault`, `OsppClient`, and `VcsWorkspace` — zero single-impl mock traits sit beside them. The `<= 500`-line ceiling applies strictly to production modules (`crates/*/src/**/*.rs`); cohesive integration journeys under `crates/*/tests/**` (including the protected `critical_*` suites) are exempt so each workflow runs in one lab lifecycle.

`VcsWorkspace::ensure_excludes(project, entries)` is the one write Slipfork makes to a repository's ignore configuration. `up` passes the project layout's excluded directories (`.slipfork/`, `.forks/`, owned by `slipfork-world`); the vcs crate names no directory itself.

- Writes only the repository's exclude file (`git rev-parse --git-path info/exclude`, shared by linked worktrees, creating `info/` if absent), never `.gitignore`.
- Anchors each entry at the repository root as `/<prefix><name>/`, so a project below the root excludes only its own directories.
- Appends only missing lines: an entry already listed in that file or ignored by any ignore file (`git check-ignore`) is skipped. Returns `Added(lines)`, `Unchanged`, or `NotInRepo`.
- Outside a git work tree it returns `NotInRepo`; on a host without `git` it writes nothing and `up` ignores the `Unavailable` error.
- An exclude file that cannot be opened for append, or read for any reason other than missing, returns `VcsError::ExcludeFile` and is left as it was. `up` shows it as one boot note with a `next:` remedy and never fails the boot.

`OciPuller` receives one injected `RegistryCredentials` store handle whose paths the composition root
resolves once (`<config>/slipfork/registries.json` at mode `0600`, plus Docker's read-only per-host
fallback). It re-reads those files on every registry resolve, so a CLI `docker login` reaches the
daemon-resident puller on its next pull without re-reading the environment or argv.

**Host process slots.** `compose/host_probes.rs` adds the reads as `HostEnv` methods (`world/host.rs`): the caller's cgroup v2 `pids` counters, the `RLIMIT_NPROC` and `RLIMIT_NOFILE` soft limits, and the `pid_max` and `threads-max` sysctls.

Only the `slipfork` composition root calls them, and `doctor` and the spawn-error path receive plain numbers. A missing or unreadable file omits its fact and never fails a probe.

**One owner for spawn failure.** `ProcessSlots` (`crates/slipfork/src/host/mod.rs`) is the only classifier of a spawn error: `ProcessSlots::read` probes the slots at failure time, and its `friendly`, `spawn`, `world` and `image` methods apply the one errno rule (`EAGAIN` or `ENOMEM`) to the covered spawn sites. `slipfork-world` and `slipfork-image` keep the raw OS error on their own error types (`io_source`, `os_errno`) and never classify it, read `/proc`, or word the friendly line.

```mermaid
flowchart LR
  Site["spawn site: __supervise, unshare, crun,\nslirp4netns, build step, daemon auto-spawn"] -->|"io::Error"| Slots["ProcessSlots (host/mod.rs)"]
  Slots -->|"errno 11 or 12"| Friendly["error: out-of-process-slots line\nnext: slipfork doctor"]
  Slots -->|"other errno"| Raw["unchanged failure"]
```

`COPY --from` accepts a stage index, a stage `AS` name, or an OCI image reference; the planner resolves the latter to a manifest digest and reconcile materializes it as an `external` node, so the network-free native builder only ever reads sealed rootfses.

**Build identity: single-owner images.**

Every build `RUN` is its own `crun` container with exactly **one** uid/gid mapping (`size: 1`): the step's effective container identity maps to the invoking host uid/gid. Default steps run as container root (`0:0`), just like a Dockerfile stage without `USER` — root inside the user namespace holds no host-root power, and every file written into the build rootfs is owned by the invoking user on the host.

`USER name` / `USER name:group` resolve against the image's own `/etc/passwd` and `/etc/group` (numeric ids accepted), and an undefined name fails the build closed instead of running as the wrong user. Earlier `RUN useradd …` steps stay visible because the image's real `/etc/passwd` is never shadowed by a synthetic one.

Root steps get Docker's default capability sets inside the user namespace, non-root steps get none, and `noNewPrivileges` is always on. Seccomp turns `chown/fchown/lchown/fchownat` into successful no-ops, so `dpkg`'s `root:shadow` chowns never fail.

`RUN` receives a read-only `APT_CONFIG` (`APT::Sandbox::User "root";`) so `apt-get` skips its sandbox user, which single mappings (forcing `setgroups=deny`) cannot support; it is never written into image metadata.

`COPY`/`ADD --chown` accepts names or numbers resolved against the destination image (fail closed on unknown users), but every copied entry is written owned by the invoking uid; `--chmod` sets the mode. The build context is never mounted, so `RUN` writes only to the rootfs and explicit cache mounts.

Under the built-in `dev` feature the runtime overlays `<project>/<build context>` at the target stage's effective `WORKDIR` and at any distinct whole-context `COPY`/`ADD` destination, so `slipfork exec` and `slipfork shell <target>` read host edits through the live mounts.

A root-context build keeps the checkout bind (the `/project` bind of the checkout) under a `WORKDIR` already at `/project`. A subfolder context is overlaid at its `WORKDIR` unless that is its own `/project/<context>` or beneath it, so `/project` shows the context's files, not the whole checkout.

That overlay hides the checkout bind at the same path, and the overlays are listed after the checkout bind so they stack on top of it. A pod path resolves against the longest overlay that contains it, so a nested destination such as `/app/src` under `/app` shows the context root, never its `src/`.

A stage whose effective `WORKDIR` is still `/` refuses the `dev` boot before any pod starts (one line + `next:`), because the rootfs root is never overlaid. A build context outside the checkout, or a node install above a hidden context, refuses the same way.

`-F -dev` keeps the image copy and its `WORKDIR`.

Runtime pods resolve the image's `USER` exactly as a build step does: `0:0` by default, mapped 1:1 onto the invoking host uid/gid, with Docker's `14`-capability set for root and an empty set for any non-root uid.

!!! info "Why one mapping"
    A single uid mapping keeps ownership deterministic and clone-cheap: the invoking host uid owns the whole rootfs, so `fork` snapshots copy ids verbatim and need no translation pass.

```mermaid
flowchart LR
  R["Dockerfile RUN"] --> U["resolve USER from rootfs /etc/passwd"]
  U --> C["crun userns: container uid -> host uid"]
```

| Known limit | Now |
| :--- | :--- |
| `chown` changes ownership | No-op (single mapping; files stay invoking-uid-owned). |
| `ls -n` / `stat` inside a step | Every path shows the step's single uid. |
| A `USER app` step | Sees image files as `app` (permissive, not Docker's per-file ownership). |
| Supplementary groups | None. |
| Subordinate uids / idmapped mounts | Not shipped: every build-store path is single-uid (invoking-uid) owned; a per-file ownership model is a later design. |

Both build steps and runtime pods pin `process.umask` to `0o022` as OCI process state installed before `execve`, never as an environment entry, so containers create `0755` directories and `0644` files even when the daemon inherited a desktop `0002`; generated trees such as wheels and `node_modules` are therefore not group-writable. Pods never write a checkout `.venv`: their venv is the world-owned `envs/` subvolume (§1), and a dev world's plain `uv run` writes that env too (the dev-world rule in the pod-environment paragraph above); a non-dev world binds no checkout.

---

## 6. One Snapshot Graph: Plan, Reconcile, Lease & GC

Edit instruction 12 of a 20-instruction `Dockerfile` and `up` rebuilds exactly the steps from 12 on while the old world keeps serving. Edit nothing and `up` rebuilds no node (`~0.1s`); a failed `RUN` never takes the running world down.

<!-- sample output -->
```console
$ slipfork up                                   # backend/Dockerfile instruction 12 edited
✓ image     backend   built      14.2s
✓ service   api       ready       0.4s
✓ Ready -> http://demo.localhost  (15.1s)
$ slipfork up                                   # desired head == leased head, all healthy
✓ Ready -> http://demo.localhost  (0.1s)
```

A failed build prints the §4 row shape (02) while the old world keeps answering:

```text
✗ image     backend   failed      84ms
  `RUN pnpm run build` failed: `crun` exited with code 1
  next: slipfork logs -r 3f9c21
```

```mermaid
flowchart LR
  FF["Forkfile + features"] --> P["plan: BuildGraph\n(pure content keys)"]
  DF["Dockerfiles + context\n(.dockerignore)"] --> P
  P --> Q{"head == lease.head\n& services healthy?"}
  Q -->|yes| Idle["Idle: no node rebuilt (~0.1s)"]
  Q -->|no| R["SnapshotStore.reconcile\nwaves: reuse sealed · build missing"]
  R -->|sealed| S["swap world to new heads\nsupervisor writes Lease"]
  R -->|failed| K["old world keeps serving"]
  S --> G["reconcile gc: unmarked nodes older than 24h (the gc verb sweeps at zero grace)"]
```

### 6.1 `BuildGraph`: nodes and the key grammar

`BuildPlanner` (`slipfork-image`) turns each `image` into nodes, and `WorldPlan` (`slipfork-world` boot) adds seed, effect, service, and world nodes. One pre-plan `RefResolver` step (`slipfork-image`, sole owner of `images/refs`) pins every `FROM` and `COPY --from` reference to a manifest digest; after that, `BuildGraph` is a pure value whose keys, edges, waves, and head are unit-tested without disk.

`BuildGraph` is the only node/edge algebra: each `BootStep` carries its `NodeKey`, and `BootGraph` becomes the scheduling view over the graph's world nodes, so the boot gate and the lease check compare the same key.

```text
key     = hex(sha256("slipfork-node-v2\0" kind "\0" arch "\0" parents "\0" canon "\0" inputs))
parents = parent keys in declared order, joined by ","          (empty for base / external)
canon   = canonical text: keyword + flags + arguments after ARG expansion, whitespace-normalized
inputs  = sorted "name=value\0" pairs listed per kind below
```

| Kind | Materialized as | Parents | `inputs` |
| :--- | :--- | :--- | :--- |
| `base` | sealed subvolume | — | `manifest=<sha256>` (`FROM` tag resolved), `platform` |
| `external` | sealed subvolume | — | `manifest=<sha256>` of a `COPY --from <ref>` image |
| `step` (`RUN`) | sealed subvolume | previous step | `config=<ENV/WORKDIR/USER/SHELL digest>`, every in-scope `ARG` value |
| `step` (`COPY`/`ADD`) | sealed subvolume | previous step (+ `--from` stage/external key) | context copy: `sources=<Merkle(path, mode, bytes or link target)>` over paths the sources match after `.dockerignore`; `--from`: `sources=from:<source key>:<paths>`; remote `ADD`: `--checksum`, else the URL |
| `image` | record only | last step | final config digest (`ENV`, `WORKDIR`, `USER`, `ENTRYPOINT`, `CMD`, `EXPOSE`) |
| `seed` | sealed subvolume (`PGDATA`) | — for an `initdb` cluster; the `initdb` seed for a cloud dump (§6.5) | `image=<key of the resolved postgres image>` (default `postgres:18`), `initdb` argv, `template_version` |
| `effect` | lease entry | image | phase, slot, rendered command, `when changed(...)` input Merkle |
| `service` | lease entry | image | canonical compiled service spec (command, env text with world values, ports, routes) |
| `world` | lease `head` | every seed, effect, service | `spec` = compiled runtime spec digest: resources, routes, domains, active features |

A `COPY --from`/`ADD --from` step's `sources` input is the **source node key** (`from:<key>:<paths>`), not a second Merkle walk of a rootfs that does not exist yet at plan time. That key already content-addresses the source tree transitively — the `external` node for an image digest, or the last materialized node of an earlier stage.

- `ENV`, `WORKDIR`, `USER`, `SHELL`, `ARG`, `LABEL`, `EXPOSE`, `CMD` create no subvolume; they fold into the next step's `config` and the `image` node.
- A `COPY` key sees only the files it copies, so an edit elsewhere in the context invalidates nothing.
- A host `COPY`/`ADD` that really brings in `.env` or `.env.*` (not `.env.example`, `.sample`, `.template`, `.dist`), `.venv`, `node_modules`, `__pycache__` or a private key (a `id_*` key, or a `.pem`/`.key` file with a `PRIVATE KEY-----` header) warns once per image, on cached builds too, and names the `.dockerignore` its context reads. It only warns: the copy still writes what it matched, and a failed build prints no stray warning. `.git` never enters an image at all, because the context walk always reserves it, so it is never named. An `up` that skips the image seal repeats nothing.
- A floating `FROM` tag resolves through the remembered tag → digest map (`images/refs`); only first sight, `docker pull`, and `--no-cache` hit the registry.
- A `seed` names its Postgres image as an input, never as a parent: a slot starts as a clone of its first sealed parent, and a `PGDATA` slot must never start as a clone of the image rootfs.
- Secret values never enter a key: keys hash `Forkfile` text and secret references, and the compiler already refuses secret-tainted `arg`s.
- The graph **head** is the `world` key; an image's head is its `image` key.
- `WorldPlan` derives seed, effect, service, and world keys from any image-key map, so a fork re-keys its world entries over its parent's leased image keys without reading a `Dockerfile` (§6.5).

### 6.2 `SnapshotStore`: reconcile

One `SnapshotStore` (`slipfork-world`, owned by `__daemon`) holds every sealed node and drives the `WorldEngine` port. It is the only writer of `<store>/snapshots/`.

```text
<store>/snapshots/
├── .lock                    # flock(2): reconcile LOCK_SH, gc LOCK_EX|LOCK_NB
├── <key>/                   # sealed BTRFS_SUBVOL_RDONLY node (base, external, step, seed)
├── <key>.json               # kind, parents, canon, line, created_ms, last_used_ms + opaque materializer facts
└── .tmp-<key>-<pid>-<n>/    # writable slot, never read by anyone else
```

`reconcile(&graph, Cache::Warm | Cache::Cold, materialize)` runs the materialized nodes reachable from the head in topological waves:

1. Register a `Pin` on every desired key, then take `LOCK_SH`; nodes within one wave run in parallel, bounded by the injected `Parallelism` value.
2. **Reuse** a node only when `<key>/` carries `BTRFS_SUBVOL_RDONLY` and `<key>.json` parses; bump `last_used_ms`. A present `<key>/` that is unsealed or recordless is destroyed and rebuilt.
3. **Build** a missing node once per key (in-process singleflight): snapshot its first parent (or create an empty subvolume) into a slot, run `materialize`, seal, write `<key>.json` by tmp + rename, and only then `rename(2)` slot → `<key>/`. Losing a rename race destroys the slot and adopts the winner.
4. **Fail** on the first error: finish siblings already running in the wave, destroy every own slot, and schedule nothing further.
5. Drop the lock and run `gc` (§6.3); the pin from step 1 keeps the new head alive at any grace.

It returns `Reconciled { head, built, reused, pruned, pin }`, or `ReconcileFailed { node, run_id, line, cause, built, reused }`. Every executed node mints a run id in the world's run catalog (§1), so the failure row's `next: slipfork logs -r <id>` always resolves; nodes sealed before a failure stay valid, so the retry resumes after them.

`materialize: Fn(&Node, &Path, &mut dyn FnMut(&str)) -> Result<Facts> + Send + Sync` is a closure the `Reconciler` builds per node kind; there is no new trait. `OciPuller` unpacks a `base` into its slot from the planned manifest digest and clones a pre-pulled `external` rootfs into its slot, `NativeImageBuilder` applies one `step` or returns an `image` node's OCI config as facts, and an `initdb` `seed` runs `initdb` in a one-shot build container on the node's resolved Postgres image through the daemon's `StepHost` (the empty slot bound as `PGDATA`, running as the image's `postgres` user because `initdb` refuses root), never a world pod.

!!! note "Externals are pre-pulled before reconcile"
    `__daemon` owns every pull: it reconciles `up`/`restart`/`docker build`/`docker pull` and pre-pulls each `COPY --from` external into `images/oci/<digest>` during reconcile, so the planner keys the `external` node by that digest and the materializer clones the sealed rootfs into the node slot.

    A `base` node (`FROM`) unpacks into its slot from the **planned manifest digest**, so a tag that moved between plan and materialize cannot change the bytes. A tag is re-resolved only when a tag-only registry returns `404` for the digest path, and the resolved digest is still required to equal the planned one.

`Cache::Cold` (`--no-cache`) re-resolves floating tags and rebuilds every materialized node. A rebuilt node replaces its same-key twin with `renameat2(RENAME_EXCHANGE)`; pods cloned from the twin are independent CoW subvolumes and keep running.

### 6.3 Leases, pins, and gc

A `Lease` is the durable record of what one world runs; it lives inside the world subvolume, so `fork` copies it in the same CoW ioctl.

```json
{"v":1,"world":"feat-auth--demo","origin":"demo","world_epoch":"k3v9…","spec":"<digest>",
 "head":"<world key over the entries below>","seeds":["<seed key>"],
 "services":{"api":{"key":"<service key>","image":"<image key>"}},
 "effects":{"backend:setup#1":{"key":"<effect key>","image":"<image key>"}}}
```

`head` is always the `world` key derived from the lease's own `spec` and entries. It therefore equals the desired head exactly when every entry is current, and any partial update recomputes it.

A setup step that installs an `@<tool>` (`uv sync`, `pnpm install`, …) may write its own lockfile into the checkout. The supervisor journals that node's settled stamp when the step exits 0 and its lockfile alone moved.

The boot then adopts the head the checkout has, and the step's stamp records the same post-step state, so the next `up` and `fork` re-run nothing. Any other edit to an input the head covers, such as a `Forkfile`, a manifest, an image context, or a journaled lockfile edited after its step, fails closed with `checkout-drift`: the boot stops and `up` names the retry.

| Who | Does what with the lease & world stamps |
| :--- | :--- |
| `__daemon` | Computes every key, hands `WorldHeads` to `__supervise`, writes `<world>/.slipfork-lease.json` atomically at `ready`, and reads `lease.head` for the Idle check. |
| `__supervise` | Writes `<world>/.slipfork-world-stamp.json` (`WorldStampStore`) paired with every `worlds/<world>.pg.<id>/.slipfork-pg-stamp.json` (`world_epoch`) at the ready checkpoint. |
| `BootScheduler` | Validates the conditional DAG via `BootGraph::with_gated` and skips `@<tool>` / `before-start` / `pre-deploy` via `StampStore` (`.slipfork/setup-*.stamp` + `WorldStamp`) iff `world_epoch` pairs match. |
| `SnapshotStore::gc` | Reads `worlds/*/.slipfork-lease.json` to mark: every lease for the reconcile sweep, running worlds only for `slipfork gc`. |

A `Pin` is the in-memory twin, registered before the first wave: a failed reconcile drops it on return, and a successful one hands it to the daemon, which drops it once the supervisor wrote the lease or the boot ended.

`gc` takes `LOCK_EX|LOCK_NB` and skips (`pruned: 0`) while any reconcile runs. It marks every `image` and `seed` key named by any lease entry or pin plus their parent closure through `<key>.json` records, then sweeps:

| Object | Kept |
| :--- | :--- |
| Node in a lease or pin closure | Always — a leased node is never destroyed. |
| Unmarked node | `24h` after `last_used_ms` (branch flips and a failed build's sealed prefix stay warm), then destroyed with its record. |
| `.tmp-*` slot | Destroyed: no reconcile holds the lock. |
| An unreadable lease | Fail closed: `gc` sweeps nothing and logs one line. |
| `worlds/`, `pods/`, `logs/`, `images/cache-mounts/` | Never touched by this reconcile sweep; failed-run logs follow the run catalog retention (§1). The `slipfork gc` verb below is the one other owner of `worlds/` and the world pod roots. |

#### The `slipfork gc` verb

`slipfork gc [--dry-run]` (`specs/02` §5) is a daemon RPC beside `drop`, in two phases that share `drop`'s code. It replaces the earlier rules that only `drop` deletes world data and that `gc` never touches `worlds/`.

1. **Worlds (`drop` in bulk):** a candidate is any root or fork whose checkout is gone and whose state is not `Live|Booting|Stopping` (a `broken` row is a candidate, as for `drop`). One typed `Refusal` decision (`Running`, `ForkActive`, `ForkCheckout`, `ForkOutsideRoot`, `StoreUnusable`) in the retire module is shared by `drop` and `gc`, so a refused world is kept and reported with that reason, never deleted.
2. **Nodes (zero-grace sweep):** `SnapshotStore::gc` takes the set of running worlds and marks only their leases plus every `Pin`, then destroys every unmarked node and `.tmp-*` slot with its record at zero grace, under `LOCK_EX|LOCK_NB`. It skips the whole sweep while a boot is in flight, because a boot seals its images before the lease that names them exists.

The retire module is the one deletion owner of a world's data, pod roots and ledger rows, for a root family and for a single fork alike. Phase 1 therefore only decides and calls it; the reconcile `gc` and the verb differ solely in which leases mark and in the grace.

A stopped world that still has a checkout keeps its row and data. `down` has unlinked its lease, so its nodes hold no mark: the sweep clears those no running world uses, and its next `up` rebuilds them cold. When a boot is in flight or a reconcile holds the lock, phase 2 reports `nodes_skipped` with `nodes_skipped_reason` naming the cause, and phase 1 still runs. An unreadable lease fails closed in its own store (the same reason, nothing swept there) while the other stores still sweep.

`SnapshotStore::gc` splits into a pure `plan` (leases, pins, records, the running set and the worlds phase 1 will delete) and an `apply` of that plan. `--dry-run` runs the same refusal decision and `plan` without `apply`, and mutates no subvolume, lease, row, pod directory or node.

A real run converges survivors first, as `drop` does. A dry run never adopts or converges: any supervisor it finds counts as running, so it can only keep more than a real run would delete.

### 6.4 Entry points

| Verb | Plans | Then |
| :--- | :--- | :--- |
| `up` | whole world | Idle iff `head == lease.head` and every service is healthy; equal head with sick pods heals them. Otherwise reconcile **while the old world serves**, and only on success stop it and boot the new heads. |
| `restart [-s S]` | whole world | Reconcile, then restart the targets on their desired image heads; the daemon hands their new entries plus the recomputed `head`, and the supervisor writes the whole lease. |
| `docker build C` | image `C` | Reconcile that subgraph and print the image id as today; no lease changes, and the next `up` reuses every node. |
| `docker pull R` | one `base` | Refresh the remembered digest for `R` and materialize it. |
| `fork` | world nodes only | Boot the parent's leased image heads, re-keying only service, effect, and world entries; no `Dockerfile` is read and nothing is materialized (§6.5). |
| `down` / `drop` | nothing | `down` unlinks the lease, so the stopped world's nodes are unmarked: the reconcile `gc` frees the unique ones after the grace window, and `slipfork gc` clears them at once. `drop` destroys the world with its lease. |
| `gc [--dry-run]` | nothing | Deletes each stopped gone-checkout world that `drop` would delete, keeping the rest with a reason, then sweeps every node no running world uses at zero grace (see "The `slipfork gc` verb"). |

`up --no-cache` and `docker build --no-cache` reconcile with `Cache::Cold`. Every entry point runs in `__daemon`, which streams the same `plan`/`started`/`finished` frames as before; `__supervise` and the `docker` CLI never construct a builder.

```mermaid
sequenceDiagram
  participant CLI
  participant D as __daemon (Reconciler)
  participant S as SnapshotStore
  participant W as __supervise (new)
  CLI->>D: up
  D->>D: plan BuildGraph → head
  D->>S: reconcile(graph)
  S-->>D: Reconciled {head, built, reused, pruned, pin}
  D->>D: stop old supervisor (only now)
  D->>W: spawn with WorldHeads
  W->>W: boot DAG, effects by lease key
  W-->>D: ready (lease written) → drop pin
```

### 6.5 Forks and world data

- World data (`worlds/<world>`, `worlds/<world>.pg.<id>`) stays mutable and named by world; only the PG `seed` is content-addressed.
- `WorldHeads` records one seed key per `postgres` resource, and `Lease.seeds` is that set, sorted and deduplicated. The key is planned on every `up`, so the head is the same before and after the first boot.
- Each seed is reconciled as its own graph, headed by the seed key, after the daemon has pulled the Postgres image: the materializer reads that sealed rootfs from `images/oci/`. The world head only hashes the key, so it needs no node on disk.
- The daemon runs that reconcile only when `worlds/<world>.pg.<id>` does not exist yet; `__supervise` then clones `snapshots/<seed key>/` and fails closed with `next: slipfork up` if it is missing or unsealed. A world or fork that already owns its `PGDATA` leases the key without rebuilding the node. `initdb` output streams live under that resource's `postgres` boot row.
- After `down` and `slipfork gc`, a swept seed costs one `initdb` for the next new world. An existing `PGDATA` is an independent CoW subvolume and loses nothing.
- A sealed cloud dump (`05` §8) is a second `seed` whose parent is the `initdb` seed: its slot starts as a clone of the empty cluster, and the dump is restored into it. A truncated stream abandons the slot, so the `initdb` seed stays intact.
- `fork` derives its service, effect, and world keys from its own compiled `Forkfile` values over the parent's leased image keys, so no context is hashed inside the `snapshot_ms` budget. Its next `up` is Idle unless an image key really differs.
- An image whose key differs because an `arg` reads a world URL keeps booting the parent's head (`cached ~1ms`); the fork's next `up` rebuilds just the steps that consume that `arg`.
- The fork's lease names its parent as `origin`; effect keys the parent already applied stay current, so hooks print `up to date`.
- A `world_epoch` mismatch between lease and PG stamp re-runs every effect, exactly as today.

!!! info "Why the cluster is a graph node"
    A cloud dump needs a parent to clone, a slot to abandon on a truncated stream, and a lease that `gc` honours. `SnapshotStore` already provides all three, so the `initdb` cluster and the dump share it instead of keeping a second staging, lock and seal path beside it.

### 6.6 Legacy paths the shipped store replaced

| Legacy (deleted) | Shipped owner |
| :--- | :--- |
| The per-image step cache in `slipfork-image` (`steps.rs`, deleted) | The step cache is the `<store>/snapshots/` nodes of `SnapshotStore` + their `<key>.json` records; `slipfork gc` clears the ones no running world uses (§6.3); `cache_mount` dirs stay in `slipfork-image` as `CacheMounts`. |
| `state_key`, whole-context `BuildContext::hash`, `base-`/`external-` keys inside `NativeImageBuilder::build` | `BuildPlanner` keys computed before execution; the builder exposes `materialize(step, slot)` and never looks up a cache. |
| Digest-named sealed rootfs directories | `SnapshotStore` `<store>/snapshots/<key>/` nodes; `OciPuller` keeps blobs and `images/refs.json`, unpacks into a snapshot slot, and TTL-sweeps `.partial-*` staging under `<images>/oci`. |
| `ImageCache` + `images/{flight,pull,log,record}.rs` | Deleted; singleflight moves into `SnapshotStore`, run notes and build logs into `Reconciler`. |
| World currentness (`up` Idle) vs conditional hook skip | `Lease` (`.slipfork-lease.json`, written by `__daemon`) owns `head` currentness and `gc` image pinning; `WorldStampStore` (`.slipfork-world-stamp.json`) + `.slipfork-pg-stamp.json` + `StampStore` (`.slipfork/setup-*.stamp`, `StepStamp`, `step_digest`, `BootGraph::with_gated`) gate `0ms` `@<tool>` and hook skips when `world_epoch` pairs match. |
| `PostgresTemplate`, `InitLock`, `<store>/templates/` | The `initdb` `seed` node of `SnapshotStore`, built by `__daemon`. `PgSeed` keeps the canonical `initdb` argv and `template_version` (`<image>/initdb/v1`), so a declared `version` or a moved image digest gets its own seed. |
| `up_plan` `fingerprint`, `Fingerprint`, registry fingerprints, `inputs_predate`, `services_bundled` | Deleted; `up_plan` compares the planned world `head` with `lease.head`. |
| `BtrfsEngine`, `StoreLayout` | Unchanged primitives; `StoreLayout` owns `snapshots_root()` and the `worlds/` layout. |

### 6.7 Shipped subsystems & delivery proof

| # | Crate · files (`<= 500` LOC each) | Depends | Proof |
| :--- | :--- | :--- | :--- |
| 1 | `slipfork-world` `snapshot/{graph,key,store,slot,gc,lease}.rs`; PG seed in `resources/pg/template.rs` | — | Unit: key grammar, waves, head, mark closure. Lab: real-Btrfs reconcile, mid-wave failure, `RENAME_EXCHANGE`, gc with zero grace. |
| 2 | `slipfork-image` `plan/{refs,planner,sources}.rs`, `builder/materialize.rs`, `OciPuller` slot unpack + re-read credentials; CLI `docker build` plans then `reconcile`s; `ImageCache` and `steps.rs` are deleted | 1 | Unit: per-`COPY` source Merkle honours `.dockerignore`. Lab: `critical_dockerfile_live` rebuilds only the edited suffix. |
| 3 | `slipfork` `daemon/reconcile/{mod,progress}.rs`; `up`/`restart`/`docker build`/`docker pull` reconcile in `__daemon`, which owns every pull (`COPY --from` externals included); supervise takes `WorldHeads`; `ImageCache` deleted | 2 | Up journey: failed `RUN` keeps the old world serving; `docker build` then `up` is all `cached`. |
| 4 | `slipfork-world` `boot/` (`schedule/{waves,gate}.rs`) + `slipfork` `up_plan` (`up/{plan,heal}.rs`) and `fork`: `Lease` replaces stamps; `BootStep` keys; Idle by head; fork re-keys world nodes; gc after reconcile; `--no-cache`; fingerprints deleted | 3 | Journey: Dockerfile/context edit leaves Idle; fork boots with zero materialization and its next `up` is Idle; `drop` + gc frees unique nodes. |

---

## 7. Transactional Fork Ledger, Flat Lineage & Convergence

Branch any live or stopped environment — root or fork — into a flat checkout at `<root>/.forks/<name>`. `slipfork ps` and `slipfork status` share one lineage renderer, and `slipfork drop` cleans up in one planned pass without stranding pods or snapshots.

<!-- sample output -->
```console
$ cd ~/slproj/test1/.forks/bonjour && slipfork fork salut
✓ fork      snapshot      184ms
✓ git       branch salut   19ms
• image     web          cached
✓ service   web           312ms
✓ salut (0.6s) -> http://salut--test1.localhost

$ cd ~/slproj/test1 && slipfork ps
● test1    ~/slproj/test1
  http://test1.localhost
    /  -> web  service  running

● bonjour  ~/slproj/test1/.forks/bonjour  ← test1
  http://bonjour--test1.localhost
    /  -> web  service  running

● salut    ~/slproj/test1/.forks/salut    ← bonjour ← test1
  http://salut--test1.localhost
    /  -> web  service  running

$ slipfork drop bonjour -f
✓ pod   web                stopped               41ms
✓ fork  snapshots bonjour  project + world data  51ms
✓ Dropped bonjour (92ms)

$ slipfork ps
● test1  ~/slproj/test1
  http://test1.localhost
    /  -> web  service  running

● salut  ~/slproj/test1/.forks/salut  ← test1
  http://salut--test1.localhost
    /  -> web  service  running
```

### 7.1 Store layer: `sea-orm` + `sea-orm-migration` on SQLite WAL

Control-plane state lives in `<state_dir>/state.db` (`0600`) via `sea-orm` (`default-features = false`, `features = ["sqlx-sqlite", "runtime-tokio", "macros"]`) and `sea-orm-migration` (`default-features = false`, `features = ["sqlx-sqlite", "runtime-tokio"]`).

The `sea-orm`/`sqlx` compile-time cost is accepted for typed `DeriveEntityModel` entities and checked `MigrationTrait` migrations; the schema is Rust code (`SchemaManager` / `sea_query`), never hand-written SQL.

`StateDb` (`ledger/db.rs`) owns a private `current_thread` `tokio::runtime::Runtime` and exposes a **100% synchronous** API — each public method enters `block_on` once over private `&DatabaseTransaction` helpers, leaking zero `async` or `block_on` outside `db.rs`.

SQLite owns **strictly** the world and fork ledger (`worlds`, `forks`). Snapshot records (`snapshots/<key>.json`, §6.2), world leases (`.slipfork-lease.json`, §6.3), and run logs (`runs/index.jsonl`, §1) stay in their file stores with zero duplicate copies.

### 7.2 Entities, migrations, pragmas & crash recovery

A second daemon is refused upfront by `flock(LOCK_EX|LOCK_NB)` on `<runtime_dir>/slipfork-daemon.lock` before `StateDb` opens.

Convergence scopes strictly to root checkouts registered in `state.db`, so isolated test daemons sharing `<mount>/.slipfork-store` never touch each other's worlds.

`StateDb::open_writer` pre-creates `state.db` (`0600`) and configures `SqliteConnectOptions` (`journal_mode(Wal)`, `synchronous(Full)`, `foreign_keys(true)`, `busy_timeout(5s)`).

It builds a `max_connections(1)` pool via `SqlxSqliteConnector::from_sqlx_sqlite_pool` and runs `Migrator::up` once before `UnixListener::bind`.

Offline CLI readers (`status` and `ps` when no daemon runs) call sync `StateDb::open_reader` (`read_only(true)`, `busy_timeout(5s)`, empty when `state.db` is absent): they never write, never walk `.forks/`, and **omit** untracked checkouts until `slipfork up` converges.

Entities live in `ledger/entity/{mod,worlds,forks}.rs` (`WorldState` as `DeriveActiveEnum`) and migrations in `ledger/migrations/{mod,m0001_create_ledger}.rs`:

| Entity (`DeriveEntityModel`) | Typed Columns & `sea_query` Constraints (`m0001_create_ledger`) |
| :--- | :--- |
| `worlds::Model` (`table_name = "worlds"`) | `id: i64` PK, `checkout_path: String` `UNIQUE`, `world_name: String`, `store_root: String`, `state: WorldState` (`Creating \| Booting \| Live \| Stopping \| Stopped \| Deleting \| Broken`, guarded by `Table::check(is_in)`), `supervisor_pid: Option<i64>`, `pods_dir: Option<String>`, `started_at_ms: Option<i64>`, `problem: Option<String>`, `updated_at_ms: i64`; `UNIQUE(store_root, world_name)` + partial unique `idx_worlds_active_name` (`Index::and_where` on `Creating..=Deleting`). |
| `forks::Model` (`table_name = "forks"`) | `world_id: i64` PK (`FK worlds.id ON DELETE CASCADE`), `root_id: i64` (`FK worlds.id ON DELETE RESTRICT`, `idx_forks_root`), `parent_id: i64` (`FK worlds.id ON DELETE RESTRICT`, `idx_forks_parent`), `name: String`, `branch: String` (default `""`), `created_at_ms: i64`, plus the owned-path record of `m0002` (§7.7); `UNIQUE(root_id, name)`. |

A root takes `<basename>` when free on `store_root`, else `<basename[..58]>-<4hex(sha256(checkout_path))>` (`world_name <= 63` bytes and `control.sock < 108` bytes enforced upfront); a duplicate active name fails closed with `next: slipfork down <world_name>`. When a row's `checkout_path` is gone and the same world name appears under a new path, `up` adopts the row by rewriting `checkout_path` (keeping its lease and world data) and logs that once; if the old path still exists, `up` refuses with the same `next:`. A dead row whose `store_root` is wholly absent is never adopted: `up` removes its family through `Core::destroy_family` (no data exists to destroy) and logs one `retired …` line, then registers the new checkout fresh. `probe_store` classifies the store before any side effect: a Btrfs store adopts, a wholly absent store (its parent folder gone too) retires, and anything else (not Btrfs, unreadable, or a folder present while its disk is unmounted) refuses with one `next:`.

Every fork deletion runs through `delete_world_row` (the **single** fork delete path): inside one transaction it enforces `forks::Entity::find_by_id(id).is_some()` (refusing root rows closed), splices child `forks.parent_id` rows to the deleted fork's parent, then deletes `worlds`.

The one root-family delete is `StateDb::retire_family` (`ledger/db/family.rs`, next to `delete_world_row`). In one transaction it re-parents every fork of the root onto the root, deletes each fork's `worlds` row (its `forks` edge cascades), then deletes the root's `worlds` row. The daemon reaches it only through `Core::destroy_family` (`daemon/lifecycle/retire.rs`), after the family's stores were probed, every Btrfs `drop_world` succeeded, and every pod root was purged. A failed destroy therefore keeps every row for a retry. `down` reaches it only when the family's stores are wholly absent, so nothing is destroyed; `drop` on a root whose checkout is gone reaches it for any store, and a dead-row `up` reaches it only when the whole family holds no data (otherwise it refuses with `next: slipfork drop`).

- **Forward-only `Migrator::up` (never auto-wipe):** `m0001_create_ledger` creates `worlds`/`forks` and later changes add numbered `MigrationTrait` files (`up` only; `down` migrations are not part of the shipped flow, and Slipfork **never** deletes `state.db` automatically).
- **Downgrade & pending-migration refusal:** `StateDb` checks `seaql_migrations` against `Migrator::migrations()` before running; unknown newer versions fail closed with `next: upgrade slipfork`, and `open_reader` refuses pending migrations with `next: slipfork up`.
- **Convergence vs DDL:** Data divergence (missing checkouts, leases, or untracked forks) is settled by `plan_converge` (§7.4), never by resetting schema; if a future migration cannot represent old rows, its `up` deletes only those rows and logs one stderr line.
- **Manual recovery (last resort, never a code path):** Stop the daemon and run `rm "$XDG_STATE_HOME/slipfork/state.db"`; the next start creates a fresh schema via `Migrator::up` and re-derives stopped worlds from disk and snapshots.
- **Process crash mid-transaction:** Mutations hold zero DB transactions across Btrfs ioctls, `CHECKPOINT`, or `git`, so uncommitted `-wal` frames lack a commit marker and are ignored on `SIGKILL`.
- **Drop crash order (`deleting` first):** A fork's deletion writes `deleting` durably before its first subvolume is destroyed, then destroys its subvolumes, then deletes its row; a `SIGKILL` anywhere in between leaves a `deleting` row that never reads as running. `drop <fork>` and `gc` resume forward, and every step tolerates a subvolume that is already gone.
- **Machine crash or power loss:** `WAL` + `synchronous(Full)` (`fdatasync` on commit, `~0.3–1.2ms`) + Btrfs CoW checksums preserve every committed row across power loss, and startup convergence settles `Creating` rows while each `Deleting` fork waits for `drop` or `gc`.

### 7.3 `ForkLedger`, flat `<root>/.forks/<name>` storage & lineage

`ForkLedger` (`slipfork-world/src/ledger/`) is a pure `StateDb` owner (`begin_fork(branch, ...)`, `publish_live`, `mark_stopping`, `mark_stopped`, `mark_deleting`, `delete_world_row`, `list`, `resolve`, `plan_converge`); `__daemon` resolves `BtrfsEngine` per row `store_root`.

`slipfork fork` branches the root **or any existing fork** with **no depth limit** into flat `<root>/.forks/<name>` under `<name>--<root>` (deleting nested `<fork>--<parent>` compounding). `begin_fork` checks `<name>--<root> <= 63` bytes and `control.sock < 108` bytes upfront.

```mermaid
flowchart LR
  Root["test1 (root)\n~/slproj/test1\nworlds/test1"] ==>|"fork bonjour"| B["bonjour--test1\n~/slproj/test1/.forks/bonjour\nparent = test1"]
  B ==>|"fork salut (from bonjour)"| S["salut--test1\n~/slproj/test1/.forks/salut\nparent = bonjour--test1"]
  B -.->|"drop bonjour (reparents salut)"| S2["salut--test1\nparent = test1 (extents intact)"]
```

!!! warning "Engine checkout invariant & ledger enumeration rule"
    A fork checkout **never** contains `.forks` or `.slipfork-store`: `BtrfsEngine` enforces this on both creation paths (unlinking non-recursive `ino == 2` `.forks` stubs immediately on subvolume snapshot, and skipping `.forks`/`.slipfork-store` on plain copy).

    `ForkLedger` rows — never directory walks — are the sole source of truth for `ps`, `status`, `drop`, and target resolution; shallow `read_dir("<root>/.forks")` runs strictly inside `converge` to detect disk-vs-ledger divergence.

- **CoW pyramid:** Btrfs snapshots are peer `FS_TREE` roots over refcounted extents, with zero backing-chain read penalty and zero clone-locks-parent restriction.
- **Image & GC reuse:** With `.git` out of build contexts, branch switches preserve `COPY` Merkles; `salut` clones `worlds/bonjour--test1` (`Lease.origin = "bonjour--test1"`), boots `bonjour`'s leased images (`cached ~1ms`), and marks its own lease for `gc`.
- **Single-node `drop`:** Dropping `bonjour` in `salut ← bonjour ← test1` splices `salut.parent_id = bonjour.parent_id` via `delete_world_row` and destroys only `bonjour`'s subvolumes, keeping `-f` strictly "discard dirty work in `bonjour`" without cascade data loss.
- **Single `plan` frame on `drop`:** `drop` announces one upfront `plan` frame (`pod <id>` rows when live + `fork snapshots <name>`, deleting `PrepFrame::fixed`), advancing `[1/N]..[N/N]` instead of `[1/1]..[4/4]`.
- **Target resolution:** Inside `<root>` or `<root>/.forks/*`, bare `<name>` resolves within that family (`UNIQUE(root_id, name)`, `name != root_world`); outside, bare `<name>` resolves if unique or fails closed (for example `next: slipfork drop salut--test1`).
- **Honest `ps` & `status` rows:** Both render root first, live forks in `(depth, name)` order with grey (`meta`) `← parent ← root` (`lineage: [...]` in `--json`), `✗`/`!` broken rows with zero sub-rows, and grey (`meta`) `○` stopped rows with zero sub-rows. A daemonless `status`/`ps` reads `state.db` read-only through `ForkLedger::open_reader`, so every ledger row prints as the `○ stopped` it really is — no daemon writes, no convergence, and a missing `state.db` is `○ No worlds running`. **Inspection never mutates:** `ps`/`status` observe liveness only and report divergence with its one `next: slipfork up` remedy; only `up`/`fork`/`drop` (and daemon start) converge. A row is `live` when the daemon owns a proven-live world or its `control.sock` answers, so a stale `stopped` row can never hide a running world; a `live` row that no longer answers renders `broken` with the one `! not answering` line whose remedy is `slipfork up`.

### 7.4 Deterministic convergence (`plan_converge` + `ConvergeExecutor`)

`ForkLedger::plan_converge` (`slipfork-world`) builds a pure `Vec<ConvergeAction>` from ledger rows and observed disk/liveness facts.

`ConvergeExecutor` (`slipfork/src/daemon/converge.rs`) runs inside `__daemon` on start and before `up`, `fork`, and `drop`, scoped strictly to roots in `state.db`. `ps`/`status` never converge: inspection is read-only observation, and any divergence it reports carries its one `next: slipfork up` remedy.

Convergence is **liveness-authoritative**: `Core::converge` probes every recorded row's pod root and every `<runtime_dir>/slipfork/pods/*/control.sock`, and passes the answering world names to `BtrfsEngine::observe`, which sets `WorldFacts.serving` and never reports a serving name as an orphan. A serving world plans **zero** actions in every state — no reap, pod sweep, mark-stopped, destroy, or row delete — so a stale `stopped`/`broken` row can never kill a running supervisor. Only `down` and `drop` stop a live world; a survivor with a stale row is adopted `live` before `up`/`down`/`restart` decide, so it is reconciled or killed instead of double-booted or silently settled.

```mermaid
stateDiagram-v2
  [*] --> creating: begin_fork (before ioctl)
  creating --> live: supervisor ready + Lease written
  creating --> [*]: crash / rollback -> reap & delete snapshots + row
  creating --> broken: crash over work -> reap pods, keep row + checkout
  live --> stopping: down
  stopping --> stopped: pods reaped
  stopped --> booting: up
  booting --> live: supervisor ready + Lease written
  booting --> stopped: crash -> reap pods, keep data
  live --> broken: checkout missing -> reap pods immediately
  stopped --> broken: fork checkout missing
  broken --> stopped: checkout restored or present on a later converge round, or `down` on missing root (unlink lease)
  broken --> deleting: mark_deleting (slipfork drop <fork>)
  stopped --> deleting: mark_deleting (slipfork drop <fork>, dirty check passed)
  deleting --> deleting: resumed by drop <fork> or gc (idempotent)
  deleting --> [*]: last subvolume gone + delete_world_row
```

`creating`, `deleting`, and `delete_world_row` are **enforced** as fork-only (`delete_world_row` refuses any root row, and `BtrfsEngine::drop_world` refuses while forks exist with `next: slipfork drop <fork>`); Slipfork never unlinks a root's `checkout_path`. A root's `worlds/<root>` is destroyed only by `drop` on a root whose checkout is gone; `down` settles such a root at `stopped` with its data, and removes it only when its store is wholly absent (nothing to destroy).

On a `broken` root, `slipfork down <root>` unlinks `worlds/<root>/.slipfork-lease.json` (freeing `gc`) and settles the row at `stopped`, keeping `UNIQUE(store_root, world_name)` intact so no other checkout can claim its `PGDATA`.

| Observed Divergence (within a registered `<root>` family) | Action (`ConvergeExecutor`) | End State & `next:` (when user action needed) |
| :--- | :--- | :--- |
| Fork row in `creating` (never reached `ready`) | Reap `supervisor_pid` + `-pgid` tree, sweep pod dirs. If `<root>/.forks/<name>` holds work (any entry other than a `.partial-*` stage), mark `broken` and keep the row, checkout, and `worlds/<fork>--<root>*`. Otherwise destroy `worlds/<fork>--<root>*` + `<root>/.forks/<name>` + `.partial-*` and `delete_world_row` (splicing children). | **Deleted** when no work is on disk (atomic fork rollback across crashes); otherwise **`stopped`**, work kept (the row is `broken` for one round of the same converge, then settles `stopped` on the next round), and `slipfork drop <fork>` removes it. Root `checkout_path` is never touched. |
| Fork row in `deleting` (`drop` or `gc` interrupted) | Reap `supervisor_pid` + `-pgid` tree only when one is recorded or alive, and sweep pod dirs. No snapshot, checkout, or row is touched. | **Left `deleting`**: `drop <fork>` and `gc` finish it, and `up` and `fork` refuse it with `next: slipfork drop <fork>`. |
| Row in `booting` or `stopping`, or `live` whose `supervisor_pid` / `control.sock` is dead | Reap surviving `-pgid` / `world_init` / `slirp4netns` tree (`reap_world_tree`), sweep `<runtime_dir>/pods/<world>` + `<store>/pods/<world>`, clear `supervisor_pid`. | **`stopped`** (checkout and `worlds/<world>` data preserved). |
| `live` row (root or fork) or `stopped` fork row + checkout missing on disk | Reap supervisor + pods immediately so **no service stays `running`**; if `worlds/<world>` is also gone on a fork, `delete_world_row`; else keep `worlds/<world>` data and mark `stopped`. | **`stopped`** (or **Deleted** when fork data is gone); fork: `next: slipfork drop <fork>`, root: `next: restore <path> or run slipfork drop <world>` (`drop` deletes the family's data and rows once nothing runs; `down` keeps them). `ps` also names `slipfork gc` beside each remedy (§5 of `specs/02`). |
| Row in `broken` + checkout restored on disk | Clear `problem` and preserve `worlds/<world>` + `.slipfork-lease.json`. | **`stopped`** (ready for warm `slipfork up`). |
| World `live` + `.slipfork-lease.json` missing or corrupt | Reap supervisor + pods, sweep pod dirs, unlink unreadable `.slipfork-lease.json` so `gc` is unblocked, preserve `worlds/<world>` + `PGDATA`. | **`stopped`** (next `slipfork up` reconciles and writes a fresh `Lease`). |
| Pods alive in `<runtime_dir>/pods/<world>` or `<store>/pods/<world>` for this family with no `live` row. Pods of a root world with no row in this store's ledger belong to another daemon or are out of convergence scope, so only `drop`, `gc` or manual removal clears them. | Send `Request::Shutdown` if `control.sock` answers, `reap_world_tree`, remove both pod directories. | **Deleted** (ephemeral pods without a `live` row are never adopted). |
| Checkout `<root>/.forks/<name>` on disk with no `forks` row | Delete empty `ino == 2` Btrfs stubs and `.partial-*` stages that hold no work (only `.partial-*` leftovers). If `<name>/Forkfile` exists, insert `stopped` row (`branch = ''` filled on next `up`, immediate parent recovered from `Lease.origin` when present in `state.db` else `root`). Any other entry is kept. | **Deleted** (empty stubs and leftover stages) or **Adopted as `stopped`** (checkouts with a `Forkfile`). A checkout with work and no `Forkfile` is **kept** and reported: `next: add its Forkfile back and run slipfork up to adopt it, or remove it by hand`. |

Converge never deletes a fork checkout that holds work. `drop` is the only verb that removes one, and it refuses uncommitted changes unless forced.
| Subvolume `worlds/<fork>--<root>*` on disk with no `forks` row and no `<root>/.forks/<fork>` checkout | Sweep `<store>/pods/<fork>--<root>` and destroy `worlds/<fork>--<root>` + `.<kind>.<pod>` clones for this `<root>`. | **Deleted** (frees mid-snapshot orphans so `slipfork fork <fork>` succeeds). |
| Snapshot in `<store>/snapshots/` with no lease | `SnapshotStore::gc` (§6.3) destroys `.tmp-*` slots immediately and unmarked `<key>/` + `<key>.json` past `24h`. | **Swept by `gc`** under `LOCK_EX\|LOCK_NB`. |

### 7.5 Ownership boundary with Snapshot Graph (§6) & refactor slices

Every runtime question has **one** canonical owner:

| Question | Sole Owner | Backing Store | Deleted Legacy Files / Types |
| :--- | :--- | :--- | :--- |
| Which worlds & forks exist, their parent lineage, checkout path, branch, and state? | `ForkLedger` (`StateDb`) | `<state_dir>/state.db` (`worlds`, `forks`) | `<state_dir>/worlds.json`, `RegistryEntry`, `daemon/registry.rs`, `WorldState`, `PrepFrame::fixed`, `world_id_for_project` |
| Which sealed image/seed nodes exist and what are their parent edges & OCI facts? | `SnapshotStore` (§6.2) | `<store>/snapshots/<key>/` + `<key>.json`, `images/refs` | `ImageCache`, per-image step directories, digest-named sealed rootfs directories (§6.6) |
| What `head`, images, and hook effects did a world commit, and is `PGDATA` paired? | `Lease` (`__daemon`) + `WorldStampStore` & `StampStore` (`__supervise`) (§6.3) | `worlds/<world>/.slipfork-{lease,world-stamp}.json`, `.slipfork-pg-stamp.json`, `<project>/.slipfork/setup-*.stamp` | `.slipfork/worlds-fingerprints.json`, `Fingerprint` |
| Is snapshot `<key>` alive or eligible for GC? | `SnapshotStore::gc` (§6.3) | `worlds/*/.slipfork-lease.json` + in-memory `Pin` closure | — |
| Is world `<world>` healthy right now? | `Daemon` liveness probe (read-only for `ps`/`status`) | `ForkLedger` `live` row + `/proc/<supervisor_pid>` + `control.sock` `List` | Stale `worlds.json` entries posing as live |
| Which step runs executed and where is their output? | `LogStore` + `RunCapture` (§1) | `<store>/logs/<world>/runs/index.jsonl` + `<run_id>.{log,idx}` | — |

| # | Crate · files (`<= 500` LOC each) | Depends | Proof |
| :--- | :--- | :--- | :--- |
| 1 | `Cargo.toml` (`sea-orm`, `sea-orm-migration`) + `slipfork-world` `ledger/{mod,db,resolve}.rs`, `ledger/entity/{mod,worlds,forks}.rs`, `ledger/migrations/{mod,m0001_create_ledger}.rs` | §6.7 #4 | Real-disk `/var/tmp` WAL suite: `Migrator::up`, concurrent read-only `open_reader`, unknown/pending migration fail-closed refusal, rollback on drop, `delete_world_row` splice, lineage & resolution. |
| 2 | `slipfork-world` `ledger/converge.rs`, `engine.rs`, `layout.rs`: flat `<root>/.forks/<name>` + `<name>--<root>` (deleting nested id compounding), `.forks` checkout-free invariant, pure `plan_converge` | 1 | Unit: `plan_converge` state matrix. Real-Btrfs lab: 3-deep fork (`salut ← bonjour ← test1`) lands flat with zero `.forks` inside checkouts and length bounds enforced. |
| 3 | `slipfork` `daemon/lifecycle/{converge,core,fork,down,ps,plan}.rs` + `daemon/mod.rs`: wire `ForkLedger` + `ConvergeExecutor`, unlink stale `worlds.json`, single-plan `drop`; delete `daemon/registry.rs`, `WorldState`, `PrepFrame::fixed`, `world_id_for_project` | 2 | Lab journey: `drop` emits one `plan` frame (`[1/N]..[N/N]`), `SIGKILL` mid-`fork` leaves zero ghosts on next `ps`, and `rm -rf .forks/<name>` reaps live pods immediately. |
| 4 | `slipfork` `status/{tree,rows,model}.rs`, `world/target.rs`, `commands/mod.rs` + `specs/02-cli-ux.md` (§3 `ps`/`status` lineage samples, §7 `drop` `plan`-frame & `--json` stream) + `TESTING_PLAN.md`: `← parent ← root` column, offline `StateDb::open_reader`, unified `Targets` | 3 | Full live Btrfs VM journey below (`tools/do_vm.py test`), zero ghosts remaining. |

Live Btrfs VM acceptance journey (Slice 4):
- Boot `test1`, fork `bonjour`, `cd .forks/bonjour && slipfork fork salut`, `cd ../salut && slipfork fork merci`: assert flat `test1/.forks/{bonjour,salut,merci}`, zero nested `.forks`, `ps` shows `merci ← salut ← bonjour ← test1`, and each fork is a Btrfs subvolume.
- Run `slipfork drop bonjour -f`: assert monotonic `[1/N]..[N/N]` plan frames, `bonjour` subvolumes removed, and `salut` (`← test1`) + `merci` (`← salut ← test1`) still answering `200 OK`.
- Remove `test1/.forks/merci` while `merci` is running, then run `slipfork ps`: assert `merci` pods are reaped (`0` `running` rows under `! checkout missing`) and `slipfork drop merci` clears all remaining subvolumes.
- Plant an untracked `worlds/ghost--test1` subvolume and a `creating` row, restart `__daemon`, and assert `ps` is clean and `slipfork fork ghost` succeeds.

### 7.6 Operational risks & latency budget

- **Pre-`1.0` `worlds.json` cutover:** `open_writer` unlinks stale `worlds.json` (zero importer); pre-upgrade worlds stay untracked until `slipfork up` (`next: slipfork up`) registers `<root>`, reaps old pods, strips `ino == 2` stubs, and adopts `.forks/*` as `stopped`.
- **SQLite WAL on Btrfs:** `state.db` sits in `<state_dir>` (outside snapshots) with normal Btrfs CoW kept on (`FS_NOCOW_FL` disables CRC32C checksums); `wal_autocheckpoint = 1000` plus `PRAGMA wal_checkpoint(TRUNCATE)` on daemon shutdown bounds `-wal` below `2 MiB`.
- **Daemon-vs-CLI binary skew:** `DaemonIdentity` replaces a stale daemon on upgrade before RPC dispatch, running `Migrator::up` once under `slipfork-daemon.lock`; downgraded binaries seeing unknown `seaql_migrations` fail closed with `next: upgrade slipfork`.
- **`fork` latency (`< 2ms` ledger cost):** `fork` commits two tiny `WAL` + `synchronous(Full)` SeaORM transactions (`creating` before `CHECKPOINT`, `live` on `ready`, `~0.5–2ms` total on SSD/NVMe), holding zero DB locks across Btrfs ioctls, `CHECKPOINT`, or `git`.

### 7.7 Owned paths: fixed rules and one locked view

`slipfork fork --as` (`02` §5) decides once what a fork may change. The kernel then refuses the write inside the world, and `slipfork owners` answers for everything on the host.

```mermaid
flowchart LR
  CO["parent checkout\nCODEOWNERS + --as list"] -->|"fork"| Row["forks row in state.db\n(rules, identities, baseline)"]
  Row -->|"up / restart"| Plan["LockPlan\n(pins + read-only paths)"]
  Plan --> View["world-init: one locked view\nof the checkout"]
  View ==>|"rbind, rslave"| Pods["every pod: /project, WORKDIR, setup, exec"]
  Row --> Ask["slipfork owners\n(people and scripts)"]
```

**What is fixed at creation.** Migration `m0002` adds to `forks` the `CODEOWNERS` path and text, the identities, and a baseline: the fork's first commit plus the blob id of each owned file that was already modified. The world never sees `state.db`, so editing `CODEOWNERS` in the fork changes nothing for that fork.

- The rules come from the parent checkout as it is on disk. When the project is a subfolder of a repository, the file is looked up from the top of the git work tree and patterns apply from there.
- `fork` refuses a parent fork whose own `slipfork owners` check fails, so a fork of a fork never makes a refused change look original. A fork that may change `CODEOWNERS` passes its version on to its own forks.
- A fork with no record (created by an older build, or adopted from disk) is given one at its next `up`: the root checkout's rules, no identity, and the merge base with the root's `HEAD` as its first commit. Owned files it had already changed are therefore reported.

**Build contexts are contained at every use.** `HeldFolder` (`slipfork-world` `layout/held.rs`) holds a folder open by its descriptor and resolves every path beneath it with `openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS)`, so a link at any component is refused. `ImageNode::paths` opens each build context, its `Dockerfile` and its `.dockerignore` that way. A context that is a symlink, passes through one, or resolves outside the project refuses the boot with a `next:` line. The boot checks every Dockerfile-built image in every world, and each dev-mount derivation (pod, one-off, setup) checks again.

- **Pods.** Each `crun` launch (boot, setup and hook runs, one-off runs, and the relaunch by `restart` and `up`) opens every context folder beneath the project again and binds that descriptor through `pins/<index>` in the pod bundle; the pin is released once `crun` has started the container. A running pod keeps the folder it launched with, so a folder replaced while a pod runs is bound at that pod's next launch.
- **Builds.** The builder receives the held context folder (`BuildFiles`), never a path. The `.dockerignore` walk, every content key and every `COPY` open each entry beneath it. A `COPY` keeps a link inside the context as a link and never reads its target. An `ADD` archive may be a relative link that stays inside the context; one that leads outside is refused, and the one descriptor opened is probed, hashed and unpacked. A `COPY` or `ADD` destination and a `COPY --from` source resolve inside the image as the image sees it (`openat2(RESOLVE_IN_ROOT)`): an absolute link names a path inside the image, `..` stops at its root, and a link at the last name is replaced, never written through.
- **The daemon's own files.** Folders inside a context (`node_modules` and `.venv` masks) and the files in `.slipfork/` are created, replaced and removed relative to a held folder. The head that decides `up` reads a `uv` manifest the same way, and a `fork` of a plain checkout copies between two held folders.
- **The `Forkfile` and its readers.** The checkout's `Forkfile` is read through its held folder by `up`, `fork`, `fmt` and `migrate`, so a link at that name is refused rather than followed. `migrate --write` refuses to replace a link at `Forkfile` either.

!!! note "Limits"
    A `COPY` or `ADD` looks a destination up once and then writes at the path that lookup returned, and the copy of a plain checkout and its rename into `.forks` use the same kind of path. No container runs in a step's rootfs while it is being written, but a process that renames a folder in the path during that window is not guarded against.

**The locked view.** `slipfork-world-init` binds the checkout once in its own mount namespace, applies the `LockPlan` there, and every pod binds from that view, never from the host path. Pods hold no `CAP_SYS_ADMIN`, and a nested user namespace gets the locks as `MNT_LOCKED`. The bind takes every mount beneath the checkout along, so a disk you mounted inside it stays visible, and a folder lock covers it.

| Rule of the plan | Why (each one was tried on Btrfs) |
| :--- | :--- |
| Bind every parent folder of a locked path onto itself (a *pin*) | Without it, `mv db db2 && mkdir db` leaves the lock on `db2`. A pinned folder answers `EBUSY` to rename, delete and exchange. |
| Pin every build context a pod binds | Every launch then binds the folder the `Forkfile` names. |
| Lock a folder as a whole when all its files, and a new file in it, would be locked; otherwise lock its owned files one by one | A free file in a read-only folder can be written in place but not replaced, and most tools replace. |
| Lock `.git` whole, and each submodule's `.git` | Locking `config` and `hooks` is not enough: a new `.git/commondir` made host `git status` run a planted command, and `git push -u` renames over `config`, which would drop a lock on that file. |
| Lock a submodule whole when a new file in it would be locked | Git lists no file inside a submodule, so its files cannot be locked one by one. |
| Reserve a missing folder (`/.opencode/`), a missing `.git`, and the `CODEOWNERS` places GitHub reads before the one in use | Slipfork creates an empty folder and locks it. Git does not list empty folders. |
| Pass `ro` on a pod bind whose source is itself locked | `crun` clears the flag on the top mount of a bind that does not ask for it, though not on the mounts below. |
| Open every path with `openat2(RESOLVE_BENEATH \| RESOLVE_NO_SYMLINKS)` | No symlink is followed. An owned symlink is bound as itself: a pod can neither remove nor repoint it, and the file it leads to keeps its own rule. A `.git` that is a symlink refuses the boot. |

Wildcards match the files git tracks or would add, so `node_modules` is never walked. A pattern with no wildcard matches its path even when git ignores it. World-owned binds (`envs/`, `node_modules`, `.venv`) stack above the view and stay writable: what a pod writes there never reaches the checkout.

| `CODEOWNERS` pattern | Matches | Does not match |
| :--- | :--- | :--- |
| `*` | every file | |
| `*.js` | `a.js`, `src/a.js` | `a.jsx` |
| `/docs/` | everything under the root `docs/` | `src/docs/a` |
| `apps/` | everything under any `apps/` folder | a file named `apps` |
| `docs/*` | `docs/a.md` | `docs/build/a.md` |
| `**/logs` | everything under any `logs` | `logs.txt` |
| `/apps/github` | that file, or everything under that folder | `x/apps/github` |

Paths are case-sensitive, `#` starts a comment anywhere on a line, and lines using `!`, `[ ]` or `\#` are invalid and skipped, as [GitHub documents](https://docs.github.com/en/repositories/managing-your-repositorys-settings-and-features/customizing-your-repository/about-code-owners). This table is the unit-test table.

**Locks that come back.** When git on the host replaces a locked file (`git switch`, `git merge`), the kernel drops the lock from every namespace without an error. World-init adds `/proc/self/mountinfo` to its `poll(2)` loop, where a lost mount raises `POLLPRI`, and binds the path again; a path that is missing at that moment is retried on every tick of the loop.

No pod launches while a lock is missing. A boot, a new plan, a launch and a `restart` wait up to 2 seconds for it, then fail with the path that could not be locked; a refused `restart` stops no pod. The daemon refuses a boot whose plan file is gone.

The new mount must be read-only before it is attached (`open_tree`, `mount_setattr`, `move_mount`): mounts propagate to running pods, but a later change of flags does not. The view is a shared mount and each pod's config asks for `rootfsPropagation: rslave`, because `crun` makes a pod's mounts private otherwise. A pin or lock leaves the view's peer group before it is attached, so nested pins do not copy each other. `up` and `restart` send a new plan, which adds locks for files that appeared since. A world started by a build without the locked view is sent nothing, because its init stops on a request it does not know: both verbs warn that `down`, then `up` places the locks.

**Cost.** On the lab VM, 1000 single-file locks take 37 ms to place plus 18 ms per pod; 5000 take 990 ms plus 926 ms per pod. Slipfork places at most 1000 single-file locks per fork, counted line by line from the top of `CODEOWNERS`. A wildcard line that would pass the limit gets no single-file locks, and `fork` names it.

**The check.** `slipfork owners` covers what a mount cannot: files that did not exist, wildcards over the limit, and symlinks.

- It looks at uncommitted and untracked files, and at commits reached from the fork's branches or `HEAD` but not from its first commit, its remote-tracking refs, or the parent's refs. An upstream merge is therefore not the fork's change.
- A file whose content equals the baseline again is not reported.
- A nested repository the fork added is reported like `.git`.
- The world cannot write `.git`, so what a check before `push` has seen is what gets pushed. The check before `commit` is an early warning.

**Hooks.** A `core.hooksPath` inside the checkout (`.husky/_`) is a file the world can write. `fork` points the fork's own `.git/config` at its locked `.git/hooks` instead, and says so.

| Limit | What still holds |
| :--- | :--- |
| A world can create a file that only a wildcard owns, such as a new `x.sql` | `slipfork owners` refuses it when it is run; the next `up` or `restart` locks it |
| A folder, or the whole project, that becomes fully owned while the fork runs | Locked as a whole only after `slipfork down`, then `slipfork up`; until then a pod can create a new file in it, and `slipfork owners` refuses that file when it is run |
| Files of a wildcard line that does not fit in the 1000 single-file locks stay writable in the world | `slipfork owners` refuses them when it is run; owning folders avoids the limit |
| An owned single file that does not exist cannot be reserved, because Slipfork cannot tell what an empty stand-in would break | Commit an empty file, or own its folder |
| Between a host git command replacing a locked file and the new lock, a pod can write it (about 30 ms on the lab VM) | `slipfork owners` sees the change when it is run |
| A hook you installed in `.git/hooks` that runs project code (`pre-commit`, `lefthook`) runs the fork's version of that code on the host | Give its configuration file an owner |
| A nested repository added with `git add` runs its own `core.fsmonitor` at the next host `git status` or `git diff`, a person's included | `slipfork owners` reports it when it is run |
| A symlink swapped after `slipfork owners` ran and before the write | The check answers for the moment it ran; a target outside the checkout is not seen |
| A dangling directory link in the middle of a path | `slipfork owners` does not refuse it, because what lies beyond it is unknown; a dangling link as the last part of the path is refused |
| Edits inside a submodule's work tree | `slipfork owners` does not read them; a submodule owned as a whole is still locked in pods |
| Whoever runs commands on the host is not limited (`--as`, `sed -i`, `git push`), and that includes an agent whose shell is not restricted | GitHub's required code owner review |

| Owner | Holds |
| :--- | :--- |
| `slipfork-vcs` `owners/` (`CodeOwners`, `OwnerPattern`) | The only `CODEOWNERS` parser and matcher, the may-this-fork-change-it decision over plain values, and the list of files a fork changed |
| `slipfork-world` `checkout/lock.rs` (`LockPlan`) and `world_init/view.rs` (`CheckoutView`) | Which paths to pin, lock and reserve, as plain values; the mounts and the re-lock loop |
| `slipfork-world` `ledger/` | The fixed record in `forks` (`m0002`) |
| `slipfork` | `--as`, `owners`, notices, and wiring; no new port or trait |

Proof: `critical_fork_live` covers no identity, the right one, another one, a user plus a team, a path with two owners, the parent rename, a host `git switch` under a running pod, and planted hooks and `core.*` commands. Pattern matching and folder folding are unit tests.
