---
description: "Get a blazing-fast cloud running in your localhost box: Slipfork is like Compose, without Docker and with opinions."
hide:
  - toc
---

![A barn swallow in flat poster colours](brand/mascot.svg){ align=right width=220 }

# Get a blazing-fast cloud running in your localhost box

Slipfork is like Compose, without Docker and with opinions. Set up your full project from scratch in a handful of seconds. Not just the project itself: the database and the S3 bucket too. Fork your environment ad infinitum for parallel agents to work on it.

The recording builds the project below from an empty folder and boots it.

<div class="asciinema-cast" data-asciinema-src="casts/hello.cast" data-cols="100" data-rows="30">
  <noscript><p><a href="casts/hello.cast">Download the recording (asciicast v2)</a></p></noscript>
</div>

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

By the end you have a Python app answering on `http://hello.localhost`, booted from one Forkfile. The steps below start from nothing and build that project.

## Getting started

The one-time install puts the `slipfork` binary on your machine.

```console
$ curl -fsSL https://offworldnexus.github.io/slipfork/install.sh | sh
```

!!! warning "Targeted platform support"

    The project needs Linux kernel features and the Btrfs file system. On ext4 or XFS,
    [mount a Btrfs workspace image](install.md#only-on-ext4-or-xfs-mount-a-btrfs-workspace-image)
    first; on other systems, run it in a VM.

!!! warning "Pre-1.0"

    The Forkfile and CLI can change between releases; report what breaks in the
    [issue tracker](https://github.com/OffworldNexus/slipfork/issues).

### Step 1

```console
$ uv init hello && cd hello
$ uv add fastapi uvicorn
```

Replace the placeholder `main.py` that `uv init` wrote with this app. uvicorn serves an ASGI app, and `main:app` in the Forkfile names it.

```python
# main.py
from fastapi import FastAPI
from fastapi.responses import PlainTextResponse

app = FastAPI()

@app.get("/")
def index():
    return PlainTextResponse("hello from hello\n")
```

The `Dockerfile` exists because Slipfork builds the runtime from it: it names the Python and puts `uv` in the image.

```dockerfile
# Dockerfile
FROM python:3.14-slim
COPY --from=ghcr.io/astral-sh/uv:latest /uv /uvx /bin/
WORKDIR /project
```

The `Forkfile` exists because it declares the world: one service, its port, the route that receives traffic, and the boot command.

```forkfile
# forkfile: 0.1

image hello . {
    service web {
        port 8000
        route /

        run: @uv run uvicorn main:app --host 0.0.0.0 --port $port
    }
}
```

Boot the world from `hello/`. The directory name is the world name, so this world answers on `http://hello.localhost`.

```console
$ slipfork up
```

```console
✓ [1/3] image  hello    cached  17ms
→ [2/3] setup  uv sync  running
  ┃ Using CPython 3.14.10 interpreter at: /usr/local/bin/python3.14
  ┃ Creating virtual environment at: /opt/slipfork/venv
  ┃ Resolved 15 packages in 3ms
  ┃    Building hello @ file:///project
  ┃       Built hello @ file:///project
  ┃ Downloading pydantic-core (2.2MiB)
  ┃  Downloaded pydantic-core
  ┃ Prepared 15 packages in 225ms
  ┃ Installed 15 packages in 73ms
  ┃  + annotated-doc==0.0.7
  ┃  + annotated-types==0.8.0
  ┃  + anyio==4.16.0
  ┃  + click==8.5.1
  ┃  + fastapi==0.165.1
  ┃  + h11==0.16.0
  ┃  + hello==0.1.0 (from file:///project)
  ┃  + idna==3.21
  ┃  + opentelemetry-api==1.45.3
  ┃  + pydantic==2.14.4
  ┃  + pydantic-core==2.50.5
  ┃  + starlette==1.10.0
  ┃  + typing-extensions==4.16.0
  ┃  + typing-inspection==0.4.5
  ┃  + uvicorn==0.55.0
✓ [2/3] setup  uv sync  ready  2.7s
→ [3/3] start  web      running  @uv run uvicorn main:app --host 0.0.0.0 --port 8000
  ┃ INFO:     Started server process [1]
  ┃ INFO:     Waiting for application startup.
  ┃ INFO:     Application startup complete.
  ┃ INFO:     Uvicorn running on http://0.0.0.0:8000 (Press CTRL+C to quit)
✓ [3/3] start  web      ready  @uv run uvicorn main:app --host 0.0.0.0 --port 8000  4.7s
✓ Ready -> http://hello.localhost
```

Call the world's URL:

```console
$ curl http://hello.localhost
```

```console
hello from hello
```

The [tutorial](tutorial/part-1.md) continues from here: a FastAPI API on PostgreSQL, a SvelteKit front, then a fork.

## Supporting services

Slipfork runs the services your app depends on, declared in the Forkfile beside the app.

```forkfile
# forkfile: 0.1
postgres pg { database app_db }
valkey cache
s3 uploads
```

| Service | Forkfile keyword | What you get |
| :--- | :--- | :--- |
| PostgreSQL 18 | [`postgres pg { database app_db }`](forkfile.md#resources) | `url`, `host`, `port`, `name`, `user`, `password` |
| Valkey | [`valkey cache`](forkfile.md#resources) | `url`, `host`, `port` |
| S3-compatible buckets | [`s3 uploads`](forkfile.md#resources) | `url`, `endpoint`, `bucket`, `access_key`, `secret_key` |

Each property hangs off the id you declare: `app_db.url`, `cache.url`, `uploads.url`. A Valkey `.url` uses the `redis://` scheme, so any Redis client connects; `slipfork shell cache` opens `valkey-cli` and `slipfork shell pg` opens `psql`.

Buckets are private by default; `policy public-read` opens one. Each bucket serves at `<bucket>.<world>.localhost`, and a fork clones the data of every service here.

### Planned, not in 0.2.0

These services are not shipped in 0.2.0.

MariaDB, MySQL, MongoDB, OpenSearch, Kafka, RabbitMQ, Neo4j, ClickHouse, Memcached, NATS, Meilisearch, Cassandra/ScyllaDB, Mailpit as a first-class resource (it already runs as an `image`, see the [Forkfile reference](forkfile.md))
