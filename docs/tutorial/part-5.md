# Writing your first Slipfork world, part 5

This tutorial begins where part 4 left off. In this part we build a production stage for the API from the same files, and switch between the two shapes with features.

Development needs a dev server, hot reload and a mounted checkout. Production bakes the code into the image and installs only the locked runtime dependencies. One Dockerfile with two stages serves both.

## One Dockerfile, two stages

### 1. Add the dev and prod stages

Replace the contents of `api/Dockerfile` with this file. The shared `base` stage holds what both shapes need, `dev` mounts your checkout, and `prod` is the last stage:

<!-- journey: replace-file -->
```dockerfile title="api/Dockerfile"
# the shared base: the Python image and uv, with no project code
FROM python:3.14-slim AS base
COPY --from=ghcr.io/astral-sh/uv:latest /uv /uvx /bin/

# dev mounts your live checkout at /project
FROM base AS dev
WORKDIR /project

# prod is the last stage: it bakes the code in and installs only the locked runtime dependencies
FROM base AS prod
WORKDIR /app
# copy only the dependency files, so this layer caches until they change
COPY pyproject.toml uv.lock README.md ./
# --no-install-project: the project itself is not installed, only its dependencies
RUN uv sync --no-dev --frozen --no-install-project
COPY . .
# --no-sync: prod installed at build time and must not install anything at boot
# $PORT is the port Slipfork injects for the service, so the command follows the Forkfile
CMD ["sh", "-c", "uv run --no-sync uvicorn app:api --host 0.0.0.0 --port $PORT"]
```

A stage is one named step of a Dockerfile. `prod` copies the code in, and `dev` does not, so the two shapes differ only in what the image contains.

## Switch with features

### 2. Choose a stage per feature

A feature is a named switch that the Forkfile reads, and `dev` is built in and on. Replace the contents of `Forkfile` with this file. The `on dev` lines are the only change for the API: they pick the `dev` stage and add `--reload`, which restarts uvicorn when the mounted checkout changes:

<!-- journey: replace-file -->
```forkfile title="Forkfile"
# forkfile: 0.1

postgres pg {
    database app_db
}

env common {
    DATABASE_URL = app_db.url
}

image api {
    use env common
    # with dev on, the dev stage builds; with it off, the last stage (prod) builds
    on dev: stage dev

    service web {
        port 8000
        route /api

        # --reload restarts uvicorn when the mounted checkout changes
        on dev: run: @uv run uvicorn app:api --reload --host 0.0.0.0 --port $port
    }
}

image front {
    # the front exists only while dev is on
    on dev {
        # the API's address inside the world, read by the server load
        env {
            API_URL = web.private_url
        }

        service front {
            port 5173
            route /

            run: @pnpm exec vite dev --host 0.0.0.0 --port $port
        }
    }
}
```

With dev on, the `on dev` blocks apply. With dev off, the same file builds the last stage and runs the image's own command. The `front` block exists only with dev on, and [part 6](part-6.md) changes that.

### 3. Boot the dev shape

Boot the world. Only the ready rows are shown here:

```console
$ slipfork up
```

```text
✓ [1/7] image     api           cached  6ms
✓ [2/7] image     front         cached  3ms
✓ [3/7] resource  pg            ready  124ms
✓ [4/7] setup     uv sync       ready  341ms
✓ [5/7] setup     pnpm install  ready  1.7s
✓ [6/7] start     web           ready  @uv run uvicorn app:api --reload --host 0.0.0.0 --port 8000  1.1s
✓ [7/7] start     front         ready  @pnpm exec vite dev --host 0.0.0.0 --port 5173  852ms
✓ Ready -> http://notes.localhost
```

### 4. Check the dev feature

List the switches this world boots with:

```console
$ slipfork features
```

```text
   FEATURE  STATE   IMPLIES
●  dev      active
```

!!! note "Philosophy"

    Dev is not a second project; it is a switch on the same one. A feature is on or off per fork, so a fork can run prod while its parent keeps dev, and the Forkfile stays the single source of truth.

## Build a production fork

Production is a fork with dev off, so the main world stays on dev. The `-F` flag edits a fork's features, and `-dev` turns dev off for that fork only.

### 5. Fork the production shape

<!-- journey: expect-fail `slipfork fork prod-check` -->
```console
$ slipfork fork prod-check -F -dev
```

```text
✓ [1/7] fork      snapshot                                 done  project + world data  52ms
✓ [2/7] git       branch prod-check                        done  checked out  2ms
• [3/7] reuse     rebuilding images (feature set changed)  up to date  <1ms
→ [4/7] image     api                                      running
...
✓ 10/10 cmd      sh -c uv run --no-sync uvicorn app:api --host 0.0.0.0 --port $PORT  <1ms
warning: image `api` copies files that usually stay out: .venv, __pycache__
next: add them to api/.dockerignore
✓ [4/7] image     api                                      cached 6 · built 4  764ms
✓ [5/7] image     front                                    cached  4ms
→ [7/7] start     web                                      running
┃ warning: Ignoring existing virtual environment linked to non-existent Python interpreter: `.venv/bin/python` -> ...
┃ Removed virtual environment at: .venv
┃ Creating virtual environment at: .venv
┃ error: Failed to spawn: uvicorn
┃   cause: No such file or directory (os error 2)
✗ [7/7] start     web                                      failed
✗ start web failed (exit 2)
  next: slipfork logs -r 0ae9ad
```

The build warns about the host's `.venv` and `__pycache__`. `COPY . .` copied them into the image, and the copied `.venv` replaced the one `uv sync` had just built. Its Python link points at your host, so `uv run` cannot start uvicorn in the image.

Slipfork does not leave a failed fork running. Check the project's worlds:

```console
$ slipfork ps
```

```text
● notes  ~/notes
  ├─ http://notes.localhost
  │  ├─ /api  ->  web    running
  │  └─ /     ->  front  running
  └─ support
     └─ postgres 18  pg  running
        └─ app_db
```

### 6. Ignore the host's files

Create `api/.dockerignore` with these two lines. `.venv` is at the root of the context, and `**/__pycache__` matches the cache folders at any depth:

```text title="api/.dockerignore"
.venv
**/__pycache__
```

The build context is the `api` folder, so these patterns leave the host's virtualenv and bytecode out of `COPY . .`.

### 7. Fork the production shape again

```console
$ slipfork fork prod-check -F -dev
```

```text
✓ [4/7] image     api                                      cached 9 · built 1  26ms
✓ [5/7] image     front                                    cached  4ms
✓ [6/7] resource  pg                                       ready  100ms
→ [7/7] start     web                                      running
┃ INFO:     Started server process [6]
┃ INFO:     Uvicorn running on http://0.0.0.0:8000 (Press CTRL+C to quit)
✓ [7/7] start     web                                      ready  1.5s
✓ prod-check (1.7s) -> http://prod-check--notes.localhost
```

The image builds without the warning, and `web` starts from the image's own command.

### 8. Ask the production stage

Ask for the `version` key the API answers under `/api`:

```console
$ curl -s http://prod-check--notes.localhost/api/db | jq
```

```text
{
  "version": "PostgreSQL 18.7 (Debian 18.7-1.pgdg13+5) on x86_64-pc-linux-gnu, compiled by gcc (Debian 14.2.0-19) 14.2.0, 64-bit"
}
```

Now ask for the root:

```console
$ curl -s -i http://prod-check--notes.localhost/ | head -n 1; curl -s -i http://prod-check--notes.localhost/ | tail -n 1
```

```text
HTTP/1.1 404 Not Found
Not Found: world `prod-check--notes` has no route for `/` (host `prod-check--notes.localhost`)
```

The root has no route, because the front exists only while dev is on. Part 6 fixes that.

The production command reads `$PORT`, so it follows the port the Forkfile declares, and not uvicorn's default.

### 9. Drop the production fork

```console
$ slipfork drop prod-check -f
```

```text
✓ [1/2] stop    prod-check  done  pods stopped  109ms
✓ [2/2] delete  prod-check  done  project + world data  24ms
✓ Dropped prod-check (135ms)
```

As in part 4, `-f` discards the fork's uncommitted files. The main world has not left dev:

```console
$ slipfork features
```

```text
   FEATURE  STATE   IMPLIES
●  dev      active
```

## Check your files

Your project should now match these files. All of them are complete:

```forkfile title="Forkfile"
# forkfile: 0.1

postgres pg {
    database app_db
}

env common {
    DATABASE_URL = app_db.url
}

image api {
    use env common
    # with dev on, the dev stage builds; with it off, the last stage (prod) builds
    on dev: stage dev

    service web {
        port 8000
        route /api

        # --reload restarts uvicorn when the mounted checkout changes
        on dev: run: @uv run uvicorn app:api --reload --host 0.0.0.0 --port $port
    }
}

image front {
    # the front exists only while dev is on
    on dev {
        # the API's address inside the world, read by the server load
        env {
            API_URL = web.private_url
        }

        service front {
            port 5173
            route /

            run: @pnpm exec vite dev --host 0.0.0.0 --port $port
        }
    }
}
```

```dockerfile title="api/Dockerfile"
# the shared base: the Python image and uv, with no project code
FROM python:3.14-slim AS base
COPY --from=ghcr.io/astral-sh/uv:latest /uv /uvx /bin/

# dev mounts your live checkout at /project
FROM base AS dev
WORKDIR /project

# prod is the last stage: it bakes the code in and installs only the locked runtime dependencies
FROM base AS prod
WORKDIR /app
# copy only the dependency files, so this layer caches until they change
COPY pyproject.toml uv.lock README.md ./
# --no-install-project: the project itself is not installed, only its dependencies
RUN uv sync --no-dev --frozen --no-install-project
COPY . .
# --no-sync: prod installed at build time and must not install anything at boot
# $PORT is the port Slipfork injects for the service, so the command follows the Forkfile
CMD ["sh", "-c", "uv run --no-sync uvicorn app:api --host 0.0.0.0 --port $PORT"]
```

```text title="api/.dockerignore"
.venv
**/__pycache__
```

## What's next?

You can now build the API for production and switch between the two shapes. In [part 6](part-6.md) you build the front the same way, and serve it with dev off.
