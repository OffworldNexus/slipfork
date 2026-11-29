# Tutorial: from a Python API to a forked world

We want to create a realistic project: a SvelteKit front-end, backed by a Python
API which itself relies on a PostgreSQL database. The tutorial shows how to set
up a development environment with Slipfork, then how to fork it so different
aspects can be worked on in parallel.

You need Linux with Btrfs and `crun`; on ext4 or XFS, [mount a workspace
image](install.md) first.

## 1. The Python API

Start with the code, the way you would without Slipfork. These commands create
`hello/` and write its `pyproject.toml` and `uv.lock`:

```console
$ uv init hello
$ cd hello
$ uv add fastapi uvicorn
```

Write the API in `hello/app.py`:

```python
# hello/app.py
from fastapi import FastAPI

api = FastAPI()

@api.get("/")
def index():
    return {"hello": "world"}
```

`uv run uvicorn app:api` serves it on `127.0.0.1:8000`; stop it once `/` answers.

Now describe how to run those files. Save the image recipe as
`hello/Dockerfile`:

```dockerfile
# hello/Dockerfile
FROM python:3.13-slim AS dev

# the build-time port, supplied by the Forkfile
ARG port

# uv runs the app from the mounted checkout
COPY --from=ghcr.io/astral-sh/uv:latest /uv /uvx /bin/

# `dev` mounts your live checkout here
WORKDIR /project
```

Save the world as `hello/Forkfile`:

```forkfile
# forkfile: 0.1

image hello . {
  on dev: stage dev
  arg port = web.port

  service web {
    port 8000
    route /

    on dev {
      run: @uv run uvicorn app:api --reload --host 0.0.0.0 --port $port
    }
  }
}
```

**What this says**

- `image hello .` names an image and builds the `Dockerfile` in this directory.
- `FROM … AS dev` names the stage; `stage dev` picks it for `dev` boots.
- `COPY --from=…uv…` puts `uv` in the image, so the `@uv` run line finds it.
- `ARG port` receives the value passed by `arg` at build time.
- `WORKDIR /project` is where your live checkout is mounted.
- `arg port = web.port` passes the service port into the build as `port`.
- `service web` declares the pod that runs your app; `web` is its id.
- `port 8000` is the public port, injected as `PORT` and read as `$port`.
- `route /` gives every path on the world domain to this service.
- `on dev { … }` holds lines that only apply while `dev` is active.
- `run:` is the boot command for this service, replacing its own `CMD`.
- `$port` becomes the declared port inside that command.

The stage's `WORKDIR` is where your checkout appears live, so edits reach the
pod without a rebuild; a stage without one refuses a `dev` boot. `arg` fills
`ARG port` before the image is sealed, and `$port` fills the boot command.

```console
$ slipfork up
✓ Ready -> http://hello.localhost
```

## 2. Add PostgreSQL

Add the database and the shared variable to `hello/Forkfile`:

```forkfile
postgres pg { database app_db }

env common {
  DATABASE_URL = app_db.url
}

image hello . {
  use env common
  on dev: stage dev
  arg port = web.port

  service web {
    port 8000
    route /

    on dev {
      run: @uv run uvicorn app:api --reload --host 0.0.0.0 --port $port
    }
  }
}
```

**What this says**

- `postgres pg` creates a PostgreSQL 18 pod named `pg`.
- `{ database app_db }` creates a database called `app_db` inside that pod.
- `app_db.url` is the connection URL, known only once the pod is ready.
- `env common` groups runtime variables under one reusable name.
- `DATABASE_URL` is the variable your app will read.
- `use env common` attaches that group to the image for the service.

The Dockerfile does not change: `env` is runtime only, never a build input.

Append the query endpoint to `hello/app.py`:

```python
# hello/app.py (append)
import os

import psycopg

@api.get("/api/db")
def db():
    with psycopg.connect(os.environ["DATABASE_URL"]) as conn:
        row = conn.execute("select version()").fetchone()

    return {"version": row[0]}
```

```console
$ uv add "psycopg[binary]"

$ slipfork up
✓ Ready -> http://hello.localhost

$ curl -s http://hello.localhost/api/db
{"version":"PostgreSQL 18…"}
```

## 3. Put a SvelteKit front on the same domain

Still in `hello/`, scaffold the app next to `app.py`, choosing pnpm when asked:

```console
$ npx sv create front
```

That creates `hello/front`; save its Dockerfile as `hello/front/Dockerfile`:

```dockerfile
# hello/front/Dockerfile
FROM node:22-slim AS dev

RUN corepack enable

# `dev` mounts `hello/front` here
WORKDIR /project/front
```

Add the front's image to `hello/Forkfile`:

```forkfile
image frontend ./front {
  on dev: stage dev

  service front {
    port 5173
    route /

    on dev {
      run: @pnpm exec vite dev --host 0.0.0.0 --port $port
    }
  }
}
```

Also change the `service web` block of `hello/Forkfile` so the API owns only
the `/api` prefix:

```forkfile
  service web {
    port 8000
    route /api

    on dev {
      run: @uv run uvicorn app:api --reload --host 0.0.0.0 --port $port
    }
  }
```

**What this says**

- `image frontend ./front` builds and works from `./front`, next to the API.
- `service front` is a second id, and service ids are unique across the file.
- `port 5173` is Vite's port, declared on the service, not under `on dev`.
- `route /` is the catch-all route for the domain.
- `@pnpm` runs a lockfile-watched install before the dev server starts.
- `route /api` on `web` claims that prefix and forwards it unchanged to the API.

The ingress picks the longest match, so `/` still reaches the front. Each image
mounts its live context at its `WORKDIR`, so both servers see your edits, and
both share one origin: no CORS, proxy or absolute API URL is needed.

```console
$ slipfork up
✓ Ready -> http://hello.localhost
```

## 4. Fork the world

```console
$ slipfork fork try-it
✓ try-it (5.2s) -> http://try-it--hello.localhost
```

The fork's checkout lands under `.forks/try-it`, and its data starts as a
snapshot of the parent's. Both worlds run at once, and writes in one stay out
of the other.

```console
$ slipfork status
```

```console
$ slipfork down
```

This stops the parent world and keeps its data for the next boot.

```console
$ slipfork drop try-it
```

This deletes the fork and its snapshots; the parent's data stays.

## Where next

* [Install](install.md) — packages, the Btrfs workspace image and uninstall.
* [The Forkfile](forkfile.md) — resources, routes, hooks and secrets.
* [CLI](cli.md) — every verb and the terminal contract.
