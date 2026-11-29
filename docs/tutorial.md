# Tutorial: from a Python API to a forked world

We want to create a realistic project: a SvelteKit front-end, backed by a Python
API which itself relies on a PostgreSQL database. The tutorial shows how to set
up a development environment with Slipfork, then how to fork it so different
aspects can be worked on in parallel.

You need Linux with Btrfs and `crun`; on ext4 or XFS, [mount a workspace
image](install.md) first.

## Why a Dockerfile, and what the Forkfile adds

Dockerfiles are familiar and have a large ecosystem of useful base images, so
Slipfork builds your environment from one. Slipfork never uses Docker: no daemon
and no containers — the image layers are unpacked and the processes run natively
under `crun` on Btrfs.

You create an environment for the project in the `Dockerfile`: base image,
system packages and runtime. You describe the infrastructure the project needs
in the `Forkfile`: services, ports, routes, PostgreSQL, Redis, S3, environment
variables and hooks. Slipfork's job is to build that environment and create that
infrastructure for you.

During development, keep the `Dockerfile` to that base environment: the
`Forkfile` installs dependencies, builds the code and starts the server, so the
first four steps stay free of project detail.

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

`uv run uvicorn app:api` serves it on `127.0.0.1:8000`; stop it once `/`
answers.

Now name the runtime those files need. Save the image recipe as
`hello/Dockerfile`:

```dockerfile
# hello/Dockerfile
FROM python:3.13-slim

# uv is the dependency manager and runner inside the world
COPY --from=ghcr.io/astral-sh/uv:latest /uv /uvx /bin/

# `dev` mounts your live checkout here
WORKDIR /project
```

Save the world as `hello/Forkfile`:

```forkfile
# forkfile: 0.1

image hello . {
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

- `image hello .` names an image and builds the `Dockerfile` here.
- `FROM python:3.13-slim` is the base image and runtime; no project code is baked in.
- `COPY --from=…uv…` puts `uv` in the image, so the `@uv` line finds it.
- `WORKDIR /project` is where your live checkout is mounted.
- `service web` declares the pod that runs your app; `web` is its id.
- `port 8000` is the public port, injected as `PORT` and read as `$port`.
- `route /` gives every path on the world domain to this service.
- `on dev { … }` gates lines on the built-in `dev` feature; here it
  changes what runs, not how the image is built.
- `run:` is the boot command for this service, replacing its own `CMD`.
- `@uv` installs the locked dependencies at boot, before the command runs.
- `$port` becomes the declared port inside that command.

`WORKDIR` is where your checkout appears live, so edits reach the pod without a
rebuild. `@uv` reads `pyproject.toml` and `uv.lock` at boot, so a new dependency
needs no image rebuild either, only a restart.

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
FROM node:22-slim

RUN corepack enable

# `dev` mounts `hello/front` here
WORKDIR /project/front
```

Add the front's image to `hello/Forkfile`:

```forkfile
image frontend ./front {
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

## 5. One base, a dev and a prod stage

Rewriting `hello/Dockerfile` splits the shared runtime from two ways to run the
code:

```dockerfile
# hello/Dockerfile
FROM python:3.13-slim AS base

# uv is the dependency manager and runner inside the world
COPY --from=ghcr.io/astral-sh/uv:latest /uv /uvx /bin/

# `dev` bind-mounts your live checkout here
FROM base AS dev
WORKDIR /project

# `prod` bakes the checkout in and installs locked runtime deps
FROM base AS prod
WORKDIR /app
COPY pyproject.toml uv.lock README.md ./
RUN uv sync --no-dev --frozen
COPY . .
CMD ["uv", "run", "--no-dev", "uvicorn", "app:api", "--host", "0.0.0.0"]
```

Keep the virtualenv and forks out of that copy. Save `hello/.dockerignore`:

```text
# hello/.dockerignore
.venv
.forks
```

Save `hello/Forkfile` so `dev` boots pick the `dev` stage, and the front exists
only in `dev`:

```forkfile
# forkfile: 0.1

postgres pg { database app_db }

env common {
  DATABASE_URL = app_db.url
}

image hello . {
  use env common
  on dev: stage dev

  service web {
    port 8000
    route /api

    on dev {
      run: @uv run uvicorn app:api --reload --host 0.0.0.0 --port $port
    }
  }
}

image frontend ./front {
  on dev {
    service front {
      port 5173
      route /

      run: @pnpm exec vite dev --host 0.0.0.0 --port $port
    }
  }
}
```

**What this says**

- `AS base` holds what both stages share: the base image, `uv`, and no project code.
- `FROM base AS dev` keeps `WORKDIR /project`, the mount point for `dev`.
- `FROM base AS prod` is the final stage, so a boot without a pick uses it.
- `RUN uv sync --no-dev --frozen` installs exactly the locked runtime deps.
- `COPY . .` puts the code in the image; `CMD` serves it on uvicorn's default
  8000.
- `on dev: stage dev` sends `dev` boots of `hello` to the `dev` stage.
- `on dev { service front { … } }` declares the front only while `dev` is on.

In `prod` nothing is mounted: the code was copied in and the image's `CMD`
runs, so an edit needs a rebuild. In `dev` the `WORKDIR /project` bind wins and
both dev servers hot-reload every change.

Build the production shape by turning the built-in `dev` feature off:

```console
$ slipfork up -F -dev
✓ Ready -> http://hello.localhost

$ curl -s http://hello.localhost/api/db
{"version":"PostgreSQL 18…"}
```

`-F -dev` turns the built-in `dev` feature off, so `hello` uses its final
`prod` stage, with no bind mount and its own `CMD`. The front and every
other dev-only service disappear from the boot. Turn `dev` back on for HMR:

```console
$ slipfork up -F dev
✓ Ready -> http://hello.localhost
```

!!! warning "`arg` is for build-time values only"

    Put `arg KEY = <expr>` under an `image` only when the build must embed a
    value, such as a front-end API URL read via `ARG` inside the `Dockerfile`.
    Runtime configuration belongs in `env`, which never reaches a build.

## Where next

* [Install](install.md) — packages, the Btrfs workspace image and uninstall.
* [The Forkfile](forkfile.md) — resources, routes, hooks and secrets.
* [CLI](cli.md) — every verb and the terminal contract.
