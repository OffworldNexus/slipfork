<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/brand/header-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset=".github/brand/header-light.svg">
  <img src=".github/brand/header-light.svg" alt="slipfork — Small bird. Whole flock." width="960">
</picture>

<p align="center">
  <a href="https://offworldnexus.github.io/slipfork/">Documentation</a> · <a href="ARCHITECTURE.md">Architecture</a>
</p>

# Get a blazing-fast cloud running in your localhost box

Slipfork is like Compose, without Docker and with opinions. Set up your full project from scratch in a handful of seconds. Not just the project itself: the database and the S3 bucket too. Fork your environment ad infinitum for parallel agents to work on it.

![Creating and running a Slipfork project, in a terminal](.github/brand/demo.gif)

Full recording with the player: https://offworldnexus.github.io/slipfork/

## The usual development hurdles

Slipfork's philosophy is to remove, fast and pragmatically, whatever slows development: slow tools and manual steps a machine could do for you.

| Hurdle | Slipfork | Docker Compose | OrbStack | Bare-metal local dev | Remote shared dev environment |
| :--- | :--- | :--- | :--- | :--- | :--- |
| Files belong to you, not root | ✅ | ❌ root by default; set `user:` per service | — | ✅ | ✅ |
| Database and bucket boot with the app | ✅ | ✅ DB; S3 via MinIO | ⚠️ Compose runs Postgres; no built-in bucket | ❌ install by hand | ❌ provisioned separately |
| A fork of the whole stack, with data | ✅ | ❌ copy volumes by hand | ⚠️ volume clones are copy-on-write; no whole-stack fork | ❌ copy by hand | ❌ a shared copy unless re-provisioned |
| Two projects run at once, no port fights | ✅ | ❌ remap ports by hand | ⚠️ `.orb.local` domains per container | ❌ same ports collide by default | ❌ shared ports |
| No Docker daemon to run | ✅ | ❌ needs Docker | ❌ runs a Docker engine in its VM | ✅ | ✅ none on laptop |
| Runs on a macOS or Windows laptop | ❌ Linux only | ✅ Docker Desktop | ✅ macOS 14+; no Windows | ✅ | ✅ from any laptop |

The Slipfork CLI is Linux-only; only its editor language server runs on macOS and Windows.

OrbStack is free for personal use; commercial use needs a paid licence.

By the end you have a Python app answering on `http://hello.localhost`, booted from one Forkfile. The steps below start from an empty folder.

## Getting started

```console
$ curl -fsSL https://offworldnexus.github.io/slipfork/install.sh | sh
```

The walkthrough builds a Python app from an empty folder; start it at [Getting started](https://offworldnexus.github.io/slipfork/#getting-started).

## Supporting services

Slipfork runs the services your app depends on, declared in the Forkfile beside the app.

```forkfile
# forkfile: 0.1
postgres pg { database app_db }
valkey cache
s3 uploads
```

| Service | Forkfile keyword | What you get | Support level |
| :--- | :--- | :--- | :--- |
| PostgreSQL 18 | [`postgres pg { database app_db }`](https://offworldnexus.github.io/slipfork/forkfile/#resources) | `url`, `host`, `port`, `name`, `user`, `password` | ◑ Supported |
| Valkey 9 | [`valkey cache`](https://offworldnexus.github.io/slipfork/forkfile/#resources) | `url`, `host`, `port` | ◑ Supported |
| S3-compatible buckets | [`s3 uploads`](https://offworldnexus.github.io/slipfork/forkfile/#resources) | `url`, `endpoint`, `bucket`, `access_key`, `secret_key` | ◑ Supported |
| CDN, cloud only | [`cdn edge`](https://offworldnexus.github.io/slipfork/forkfile/#resources) inside an `s3` | cloud binding; nothing boots locally | ◔ Experimental |
| Mailpit as a first-class resource | not shipped | runs today as an [`image`](https://offworldnexus.github.io/slipfork/forkfile/) | ○ Planned |
| MariaDB, MySQL, MongoDB, OpenSearch, Kafka, RabbitMQ, Neo4j, ClickHouse, Memcached, NATS, Meilisearch, Cassandra/ScyllaDB | not shipped | not shipped | ○ Planned |

Each property hangs off the id you declare: `app_db.url`, `cache.url`, `uploads.url`. A Valkey `.url` uses the `redis://` scheme, so any Redis client connects; `slipfork shell cache` opens `valkey-cli` and `slipfork shell pg` opens `psql`.

Buckets are private by default; `policy public-read` opens one. Each bucket serves at `<bucket>.<world>.localhost`, and a fork clones the data of every service here.

### Support levels

Each level is earned by evidence in this repository, not by opinion.

| Level | Earned when | Check it |
| :--- | :--- | :--- |
| ○ Planned | The binary has no keyword for it; a Forkfile that uses it fails the check. | Declare it: the check fails |
| ◔ Experimental | The binary parses and checks it, and a repository test covers that. The CI `live` job does not boot it. | The test suite |
| ◑ Supported | The CI `live` job boots it on real Btrfs: PostgreSQL and Valkey under `crun`, S3 as the native server with no pod. A fork clones its data in that job. | `make live-test` in CI |
| ● Battle-tested | Supported, plus a real-use report filed as a GitHub issue in this repository that names the project and how long it has been used. | No service has one yet, so none is awarded |

## Worlds and forks

A **world** is the running stack declared by one `Forkfile`. A **fork** is a copy-on-write snapshot of that world and your checkout, booted on its own URL.

```mermaid
flowchart LR
  F["Forkfile"] -->|"slipfork up"| W["World acme-shop\nhttp://acme-shop.localhost"]
  W -->|"slipfork fork billing-api"| K["Fork billing-api\nhttp://billing-api--acme-shop.localhost"]
  K -->|"slipfork drop billing-api"| R["Snapshots deleted"]
```

Checkout dependencies, database pages and bucket objects already live on Btrfs, so a fork is a snapshot, not a rebuild.

`dev` is the default: `slipfork up` mounts your checkout at `/project` for live reload. Boot a fork with `-F -dev` to run each image's own `ENTRYPOINT` and `CMD`.

The daily verbs, one line each:

```bash
slipfork up                  # boot the world and print ✓ Ready -> <url>, or up to date when nothing changed
slipfork restart web         # recycle one service, e.g. after a source edit in a mounted checkout
slipfork fork feat-auth      # snapshot code and data, boot a fork on its own URL
slipfork drop feat-auth      # stop the fork and delete its snapshots
slipfork gc --dry-run        # list what gc would delete; nothing changes
slipfork status              # one tree of every running world and its forks
slipfork logs -f api         # stream merged logs, one labelled column per service
slipfork shell pg            # interactive psql; api is bash, cache is valkey-cli
slipfork features +mail      # show features, or persist +mail/-dev/reset for the next boot
slipfork down                # stop the world, keep the data subvolumes
```

## Install

Each command installs the package once the installer has added the signed repository; the last line is the no-root tarball. Details: [Install](docs/install.md).

```bash
# Debian, Ubuntu (apt.offworld-nexus.app)
sudo apt-get install -y slipfork

# Fedora, RHEL, Rocky, Alma (rpm.offworld-nexus.app)
sudo dnf install -y slipfork

# openSUSE (rpm.offworld-nexus.app)
sudo zypper install -y slipfork

# Alpine (apk.offworld-nexus.app)
sudo apk add slipfork

# Arch Linux (arch.offworld-nexus.app)
sudo pacman -S --needed slipfork

# Any Linux, no root (dl.offworld-nexus.app)
curl -fsSL https://offworldnexus.github.io/slipfork/install.sh | sh -s -- --user
```

## Requirements

`slipfork` needs a Linux host with a Btrfs filesystem, `crun`, and `slirp4netns` on `PATH`.
`slipfork doctor` checks exactly those things and prints one `next:` remedy per failing row. No Docker is required.

!!! warning "Editors on macOS and Windows"

    The `slipfork` CLI is Linux-only because worlds need Btrfs and Linux namespaces. The standalone
    `slipfork-lsp` language server has no such dependency and ships for Linux, macOS and Windows.

## Documentation

* [Tutorial](docs/tutorial/part-1.md) — build a project step by step, starting with part 1.
* [Install](docs/install.md) — `.deb`, `.rpm`, pacman, APK, the daemon and the `:80` ingress.
* [The Forkfile](docs/forkfile.md) — the complete `# forkfile: 0.1` language.
* [CLI](docs/cli.md) — daily verbs, domain trees, progress and `NO_COLOR`.

!!! warning "Pre-1.0"

    The Forkfile and CLI can change between releases; report what breaks in the
    [issue tracker](https://github.com/OffworldNexus/slipfork/issues).

The docs are served by a Slipfork world: run `make docs-serve` and open
`http://<repo-dir>.localhost`, then `make docs-stop` to tear it down.

Release history lives in [CHANGELOG.md](CHANGELOG.md).
