# Under the hood

One `slipfork` binary boots your entire stack on native Btrfs subvolumes and `crun`, behind one
`.localhost` edge. There is no Docker daemon, no VM, and no second daemon executable.

```console
$ slipfork up
✓ Ready -> http://acme-shop.localhost
```

Every local command is a thin client of **one per-user daemon**. That daemon owns worlds, pods,
snapshots, secrets and the routing table, so `status`, `logs` and `fork` all read the same truth.

```mermaid
flowchart LR
  CLI["slipfork CLI"] -->|"NDJSON over daemon.sock"| D["per-user daemon"]
  D --> W["world namespace<br/>user + net + ipc"]
  W --> A["crun pod: web :8000"]
  W --> P["crun pod: pg :5432"]
  W --> R["crun pod: valkey cache :6379"]
  B["browser / agent"] -->|"http://acme-shop.localhost"| S[":80 ingress socket"]
  S -->|"accepted fd"| D
  D -->|"route + stream"| A
```

| Piece | Owns | Lives at |
| :--- | :--- | :--- |
| CLI | argv, rendering, `next:` remedies | your terminal |
| Daemon | worlds, lifecycle, routing, vault | `$XDG_RUNTIME_DIR/daemon.sock` |
| World namespace | one user + net + ipc namespace per world | kernel |
| Pods | one `crun` container per service, resource or setup step | world namespace |

!!! info "The daemon is the same binary"

    The packaged user unit runs `slipfork` in its daemon mode; there is no separate daemon package
    or executable.

## Pure Btrfs, no hybrid layers

A Btrfs checkout is a subvolume, and a fork of it is a copy-on-write snapshot. A plain directory on the same mount is copied instead. Images, build steps and world data share one store on that mount, and a project off Btrfs is refused.

```text
<btrfs mount>/
├── home/you/projects/acme-shop/        # project: code, node_modules, .slipfork/
│   └── .forks/
│       └── billing-api/                # fork checkout, a CoW snapshot
└── .slipfork-store/
    ├── snapshots/                      # sealed base and build-step subvolumes
    ├── images/                         # OCI blobs and image tag digests
    ├── logs/<world>/                   # pod logs and one log per run
    ├── pods/<world>/                   # writable pod rootfs clones, deleted on down
    └── worlds/
        ├── acme-shop/                  # s3 and valkey data, lease and stamps
        ├── acme-shop.pg.pg/            # PostgreSQL data (PGDATA)
        └── billing-api--acme-shop/     # fork world data, a CoW snapshot
```

## A fork is two snapshots and one URL

`slipfork fork billing-api` checkpoints the live databases, snapshots the project and world data
subvolumes, then boots the fork through the ordinary `up` path.

```mermaid
flowchart LR
  Proj["project subvolume"] ==>|"CoW snapshot"| ForkProj[".forks/billing-api"]
  Data["worlds/acme-shop"] ==>|"CoW snapshot"| ForkData["worlds/billing-api--acme-shop"]
  Img["snapshots + images"] -.->|"CoW rootfs per pod"| Up["boot DAG"]
  ForkProj --> Up
  ForkData --> Up
  Up --> URL["http://billing-api--acme-shop.localhost"]
```

A fork inherits the world's pod venv under `envs/`, `node_modules`, the live PostgreSQL, Valkey and bucket data, and the `.slipfork/` stamps that keep `when changed` steps current.

On the 4-vCPU reference VM, the snapshot step typically takes a few hundred milliseconds (median about `230ms`), and it stays in the same order of magnitude as the project grows (asserted: the fork is a copy-on-write subvolume, and a checkout 128x larger costs at most 10x as much).

A real 8-component `uvicorn --reload` + `vite dev` stack reaches all components ready and `200 OK` at a `~6-7s` median on the 4-vCPU dev VM (ceiling `< 15.0s`), because the app's own start-up (uvicorn bind, vite first-request transforms) dominates that time.

`slipfork drop billing-api` stops the fork world first, refuses a dirty checkout or a fork whose commits no other ref keeps unless you pass `-f`, then deletes both snapshots. "Keeps" means a branch, tag, stash entry or `HEAD` of the parent, or a remote-tracking ref of the fork, reaches the commit. The fork's own branches, tags, stash entries and detached `HEAD` are checked the same way.

## Native image engine

Upstream images are pulled straight from an OCI registry over HTTPS and unpacked once into read-only Btrfs subvolumes. A `Dockerfile` is evaluated natively; every `RUN` becomes a cached step subvolume, so a rebuild is a snapshot instead of a replay.

| Instruction | Native behaviour |
| :--- | :--- |
| `FROM` | Pull and cache the OCI layer set, then a writable CoW snapshot |
| `ARG` | Build-time values only; never runtime `env` |
| `RUN` | Execute in `crun`, snapshot the result as a cache step |
| `COPY` / `ADD` | Copy from the build context or another stage, honour `.dockerignore` |
| `CMD` / `ENTRYPOINT` | Recorded in the pod spec, not baked as a shell string |

Secrets never enter an image layer or a build step. Pod bundles, including their runtime env, live on a tmpfs under `$XDG_RUNTIME_DIR/slipfork/pods/<world>`, so a reboot clears them.

## The boot DAG

`@uv`, `@pnpm` and friends synthesize one deduplicated install node per `(image, lockfile directory)`, so two services that need the same install share it. In a dev world each node install writes a world-owned `node_modules` that every pod of its image overmounts over the checkout's, so the host and the pods never share one tree.

```mermaid
flowchart LR
  Res["resources: pg, cache, uploads"] --> Backend["image: api"]
  Res --> Frontend["image: web"]
  Backend --> Uv["@uv: uv sync<br/>pyproject.toml, uv.lock"]
  Frontend --> Pnpm["@pnpm: pnpm install<br/>pnpm-lock.yaml"]
  Uv --> Hook["api pre-deploy: alembic upgrade"]
  Hook --> Api["service api :8000"]
  Uv --> Worker["service worker"]
  Pnpm --> Web["service web :5173"]
  Api --> Ready[".localhost ready"]
  Worker --> Ready
  Web --> Ready
```

An unchanged stamp skips its step in under a millisecond and prints `(up to date)`. A changed lockfile re-runs only that install node, then its dependants.

## The `:80` edge

The privileged part is one systemd socket. Each accepted connection is handed to your unprivileged daemon, which makes every routing decision from the evaluated `Forkfile`.

```mermaid
sequenceDiagram
  autonumber
  participant B as browser
  participant S as slipfork-ingress.socket
  participant D as per-user daemon
  participant P as world pod
  B->>S: GET http://acme-shop.localhost/api/users
  S->>D: ingress.accept with accepted fd over SCM_RIGHTS
  D->>D: match authority, then longest path prefix
  D->>P: 127.0.0.1:8000
  P-->>B: response streamed back to the browser
```

The ingress holds no route table: it forwards one descriptor, and the daemon matches the authority and the longest path prefix.

!!! warning "Nothing listens on `:80` until you install the socket"

    On systemd distros, the package enables `slipfork-ingress.socket` for the user who ran `sudo`.
    Until that socket is active, no `.localhost` URL answers, even with the user daemon running.

## Who owns what

| Crate | Responsibility |
| :--- | :--- |
| `slipfork` | CLI, rendering, daemon composition, control plane |
| `slipfork-forkfile` | parse, typecheck, evaluate, `fmt`, `migrate` |
| `slipfork-world` | subvolumes, snapshots, namespaces, pods, boot/reap |
| `slipfork-image` | OCI pulls and native `Dockerfile` builds |
| `slipfork-ingress` | HTTP/WS framing and `.localhost` route matching |
| `slipfork-ospp` | OSPP v1, extremely experimental with no production server yet: the wire client for letting CI/CD export development secrets to local environments (frames, HPKE, sealed dumps) |
| `slipfork-vcs` | worktrees, branch topology, dirty snapshots |

## One PTY, one log file

`slipfork shell <target>` never nests a shell wrapper. The daemon asks `crun exec` for a console socket and receives the PTY master over `SCM_RIGHTS`; a raw-mode guard restores your terminal on exit. Resizes are forwarded as `TIOCSWINSZ` on `SIGWINCH`.

```mermaid
sequenceDiagram
  autonumber
  participant T as terminal
  participant D as per-user daemon
  participant C as crun exec
  participant P as pod
  T->>D: slipfork shell pg
  D->>C: exec --tty --console-socket sock
  C-->>D: /dev/pts/N master via SCM_RIGHTS
  D->>P: psql on the app_db database
  P-->>T: bytes over the forwarded PTY
  T->>D: SIGWINCH cols rows
  D->>P: ioctl(TIOCSWINSZ)
```

Service and image targets open `bash` when the rootfs has it (prompt `(<world>:<target>) \w$ `) and `sh` otherwise; postgres targets open `psql`, and valkey targets open `valkey-cli`.

During a boot, each build, setup, hook or service start streams its output under its own `[i/n]` row, and the boot bar keeps exactly one row per task. Each of those runs also keeps its capture in `<store>/logs/<world>/runs/<run_id>.log`. Pod output after boot lands in `<store>/logs/<world>/<id>.log`, which `slipfork logs` reads.

`slipfork logs -r` replays the failed run after a cold `up`, and `slipfork logs --runs` lists every recorded run.

## Where next

* [OSPP v1](ospp.md) — extremely experimental, with no production server yet. It is the contract for letting CI/CD export development secrets to local environments; `slipfork up` does not use it yet.
* [Agents & OpenCode](agents-and-opencode.md) — one fork per agent session.
* [Troubleshooting](troubleshooting.md) — the real message behind every failed boot.
