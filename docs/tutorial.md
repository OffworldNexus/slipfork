# Tutorial: from a Python API to a forked world

We want to create a realistic project: a SvelteKit front-end, backed by a Python
API which itself relies on a PostgreSQL database. The tutorial shows how to set
up a development environment with Slipfork, then how to fork it so different
aspects can be worked on in parallel.

!!! warning "You need Btrfs"

    ```console
    $ findmnt -no FSTYPE -T .
    btrfs
    ```

    Anything other than `btrfs` means your checkout is not on Btrfs: for real use install
    Linux on a Btrfs disk, or — on ext4 or XFS — [mount a workspace image](install.md#only-on-ext4-or-xfs-mount-a-btrfs-workspace-image)
    as a development convenience (a sparse file mounted by a systemd `.mount`, mount point
    picked by `SLIPFORK_WORKSPACE`; recipe on the install page).

## Why a Dockerfile, and what the Forkfile adds

Dockerfiles are familiar and have a large ecosystem of useful base images, so
Slipfork builds your environment from one. Slipfork never uses Docker: no daemon
and no containers — the image layers are unpacked and the processes run
natively under `crun` on Btrfs.

You create an environment for the project in the `Dockerfile`: base image,
system packages and runtime. You describe the infrastructure the project needs
in the `Forkfile`: services, ports, routes, PostgreSQL, Redis, S3, environment
variables and hooks. Slipfork's job is to build that environment and create that
infrastructure for you.

Over the next steps we build the `Dockerfile`/`Forkfile` duo gradually: first it
only handles a local development environment, and in the last step it handles
both local development and a deployed (production) build.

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

# your live checkout is mounted here
WORKDIR /project
```

Save the world as `hello/Forkfile`:

```forkfile
# forkfile: 0.1

image hello . {
  service web {
    port 8000
    route /

    run: @uv run uvicorn app:api --host 0.0.0.0 --port $port
  }
}
```

**What this says**

- `image hello .` names an image and builds the `Dockerfile` here.
- `FROM python:3.13-slim` is the base image and runtime; no project code is
  baked in.
- `COPY --from=…uv…` puts `uv` in the image, so `run:` finds it.
- `WORKDIR /project` is where your live checkout is mounted.
- `service web` declares the pod that runs your app; `web` is its id.
- `port 8000` is the public port, injected as `PORT` and read as `$port`.
- `route /` gives every path on the world domain to this service.
- `run:` is the service's boot command, replacing its own `CMD`.
- `$port` becomes the declared port inside that command.
- `@uv` is a prequel: Slipfork runs the lockfile's `uv sync` once for this image
  as its own cached step, then starts the installed binary — dependencies
  install once, not inside every start.

Your checkout is bind-mounted at that `WORKDIR`, transparently: host inotify
events cross it, so a dev server, HMR or auto-reload sees your edits without a
rebuild. A stage with no `WORKDIR` has nowhere to mount and refuses a `dev` boot.

The pod's identity maps back to your host user, so everything it writes —
`uv sync`'s `.venv`, codegen, formatters, test snapshots — lands owned by you,
never root: no root-owned files, no `sudo chown`.

`uv run` on its own would sync implicitly at each start; the `@uv` prequel makes
that install an explicit, stamp-gated step, so a new dependency needs only a
restart, no image rebuild.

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

    run: @uv run uvicorn app:api --host 0.0.0.0 --port $port
  }
}
```

Declaring `postgres pg` in the `Forkfile` means Slipfork creates it, wires its
URL into `env`, and snapshots its data with the world — nothing to install or
connect by hand.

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

That creates `hello/front`. Install once so it writes `pnpm-lock.yaml`, which
later boots install from:

```console
$ cd front && pnpm install && cd ..
```

Save its Dockerfile as `hello/front/Dockerfile`:

```dockerfile
# hello/front/Dockerfile
FROM node:22-slim

RUN corepack enable

# `hello/front` is mounted here
WORKDIR /project/front
```

Add the front's image to `hello/Forkfile`:

```forkfile
image frontend ./front {
  service front {
    port 5173
    route /

    run: @pnpm exec vite dev --host 0.0.0.0 --port $port
  }
}
```

Also change the `service web` block of `hello/Forkfile` so the API owns only
the `/api` prefix:

```forkfile
  service web {
    port 8000
    route /api

    run: @uv run uvicorn app:api --host 0.0.0.0 --port $port
  }
```

**What this says**

- `image frontend ./front` builds and works from `./front`, next to the API.
- `service front` is a second id, and service ids are unique across the file.
- `port 5173` is Vite's port, declared on the service.
- `route /` is the catch-all route for the domain.
- `@pnpm` is the same prequel: one `pnpm install` for the image as a cached
  step, then `node_modules/.bin/vite` starts on the service port.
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

## 5. One Dockerfile for development and production

Development wants a dev server, hot module replacement, and a source tree you
can mount. Production wants compiled artifacts, no dev dependencies, and nothing
watching for edits.

Two Dockerfiles drift apart, so one multi-stage Dockerfile plus feature switches
keeps a single source of truth:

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
CMD ["uv", "run", "--no-sync", "uvicorn", "app:api", "--host", "0.0.0.0"]
```

Keep the virtualenv and forks out of that copy. Save `hello/.dockerignore`:

```text
# hello/.dockerignore
.venv
.forks
```

Save `hello/Forkfile` so `dev` boots pick the `dev` stage, and the front exists
only while `dev` is on:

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

- `AS base` shares the base image and `uv` with no project code: one source of
  truth for both stages.
- `FROM base AS dev` keeps `/project` as the mount point, because dev needs
  source it can mount.
- `FROM base AS prod` is final, so a boot without a pick uses it; prod is what
  ships.
- `RUN uv sync --no-dev --frozen` installs only locked runtime deps: smaller
  image, faster start, no dev-only code.
- `COPY . .` puts the code in the image and `CMD` serves it on uvicorn's default
  8000; `--no-sync` because prod installed at build time and must not sync or
  install dev deps at boot.
- `on dev: stage dev` picks the dev stage only while `dev` is on, so no rebuild
  is needed to choose.
- `on dev { … }` applies its lines only when the `dev` feature is on — here
  the `dev` stage, `--reload`, and the front.
- `@uv` / `@pnpm` are the boot prequels from steps 1 and 3; they belong inside
  `on dev` because they install dev dependencies, while `prod` installs from
  the lockfile at build time and its `CMD` passes `--no-sync`.
- `--reload` is uvicorn's own watcher over the mounted checkout: that is the dev
  loop (edit → reload), and prod's `CMD` has no watcher.
- `on dev { service front { … } }` declares the front only while `dev` is on,
  because a built front is a static artifact, not a dev server.

In `dev` the checkout is bind-mounted, so an edit reaches hot reload with no
rebuild; in `prod` the code was copied in, so an edit needs a rebuild.

### Features are named switches

1. A feature is a named on/off switch; `dev` is built in and on for local
   commands, and `on <expr>` gates Forkfile lines — stages, `arg`s, `run:`
   commands, dev-only services — so one file serves every shape.
2. `on <expr>` accepts `dev`, `!dev`, `dev & mail`, and `staging | preview`, so
   one source of truth expresses several configurations without copying files;
   `on dev { … } else { … }` covers the negative case in one block.
3. Groups imply members: `features { dev = [mail] mail }` turns `mail` on with
   `dev`, so you toggle one switch instead of five.
4. Declare your own with `features { seed }`, then gate lines with
   `on seed { … }`, so project-specific behaviour stays opt-in without
   touching the shared path.
5. `-F <feature>` edits the set for one command (`-F seed`, `-F +seed`,
   `-F -dev`, `-F dev,mail`) and `--no-default-features` starts empty, so you
   reproduce the prod shape or toggle one behaviour without editing files.
6. `slipfork features` prints the resolved set with what implies what, and
   `slipfork features +seed` / `-dev` / `reset` persist the edits in
   `.slipfork/features.json`, so the choice survives the next command instead of
   being retyped.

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
