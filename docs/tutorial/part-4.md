# Writing your first Slipfork world, part 4

This tutorial begins where part 3 left off. In this part we build a production shape from the same files and switch between the two shapes with features.

Development needs a dev server, hot reload and a mounted checkout. Production bakes the code into the image and installs only the locked runtime dependencies. One Dockerfile with two stages serves both.

## One Dockerfile, two stages

Replace the contents of `api/Dockerfile` with the two-stage version:

```dockerfile title="api/Dockerfile"
# the shared base: the Python image and uv, with no project code
FROM python:3.14-slim AS base
COPY --from=ghcr.io/astral-sh/uv:latest /uv /uvx /bin/

# dev mounts your live checkout at /project
FROM base AS dev
WORKDIR /project

# prod is the last stage, so a boot without dev builds it:
# it bakes the code in and installs only the locked runtime dependencies
FROM base AS prod
WORKDIR /app
# copy only the dependency files, so this layer caches until they change
COPY pyproject.toml uv.lock README.md ./
# --no-install-project: the project itself is not installed, only its dependencies
RUN uv sync --no-dev --frozen --no-install-project
COPY . .
# --no-sync: prod installed at build time and must not install anything at boot
# port 8000 is uvicorn's default, matching the port the Forkfile declares
CMD ["uv", "run", "--no-sync", "uvicorn", "app:api", "--host", "0.0.0.0"]
```

A stage is one named step of a Dockerfile. `dev` mounts your checkout at `/project`, and `prod` copies it in, so both shapes start from the same base.

Create a file `api/.dockerignore` with the following content, so the prod copy leaves out the host's virtualenv and the bytecode the host has cached:

```text title="api/.dockerignore"
.venv
__pycache__
```

prod copies the whole `api/` folder into the image with `COPY . .`, so anything you leave out of the context stays out of the image.

## Switch with features

A feature is a named switch that the Forkfile reads, and `dev` is built in and on. Replace the contents of `Forkfile` with the following:

```forkfile title="Forkfile"
# forkfile: 0.1

postgres pg {
    database app_db
}

env common {
    DATABASE_URL = app_db.url
}

image api api {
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

image front front {
    # the front exists only while dev is on
    on dev {
        # the API's address inside the world, read by the server load
        env {
            API_URL = web.url
        }

        service front {
            port 5173
            route /

            run: @pnpm exec vite dev --host 0.0.0.0 --port $port
        }
    }
}
```

`on dev: stage dev` picks the dev stage, and the `on dev` blocks add the dev-only commands, the front and its `API_URL`. With dev off, the same file builds prod and runs the image's own command.

Your project should now look like. The `.svelte-kit` folder is new: Vite wrote it during part 3's first boot, and the tree lists it too:

```text
notes
├── .slipfork
│   ├── setup-80a961258cf2d05b.stamp
│   ├── setup-e30c5c6bb1423960.stamp
│   └── setup-writes.json
├── Forkfile
├── api
│   ├── .dockerignore
│   ├── .python-version
│   ├── Dockerfile
│   ├── README.md
│   ├── app.py
│   ├── pyproject.toml
│   ├── src
│   │   └── api
│   │       └── __init__.py
│   └── uv.lock
└── front
    ├── .gitignore
    ├── .svelte-kit
    │   ├── generated
    │   │   ├── build
    │   │   │   ├── app-manifest.js
    │   │   │   ├── client
    │   │   │   │   ├── app.js
    │   │   │   │   ├── matchers.js
    │   │   │   │   └── nodes
    │   │   │   │       ├── 0.js
    │   │   │   │       ├── 1.js
    │   │   │   │       └── 2.js
    │   │   │   ├── server.js
    │   │   │   └── shared
    │   │   │       └── error-template.js
    │   │   └── dev
    │   │       ├── app-manifest.js
    │   │       ├── client
    │   │       │   ├── app.js
    │   │       │   ├── matchers.js
    │   │       │   └── nodes
    │   │       │       ├── 0.js
    │   │       │       ├── 1.js
    │   │       │       └── 2.js
    │   │       ├── env
    │   │       │   ├── config.js
    │   │       │   ├── private
    │   │       │   │   └── server.js
    │   │       │   ├── public
    │   │       │   │   ├── client.js
    │   │       │   │   └── server.js
    │   │       │   └── service-worker.js
    │   │       ├── server.js
    │   │       └── shared
    │   │           └── error-template.js
    │   └── types
    │       ├── route_meta_data.json
    │       └── src
    │           └── routes
    │               ├── $types.d.ts
    │               └── proxy+page.server.ts
    ├── .vscode
    │   └── extensions.json
    ├── Dockerfile
    ├── README.md
    ├── package.json
    ├── pnpm-lock.yaml
    ├── pnpm-workspace.yaml
    ├── src
    │   ├── app.d.ts
    │   ├── app.html
    │   ├── env.ts
    │   ├── lib
    │   │   ├── assets
    │   │   │   └── favicon.svg
    │   │   └── index.ts
    │   └── routes
    │       ├── +layout.svelte
    │       ├── +page.server.ts
    │       └── +page.svelte
    ├── static
    │   └── robots.txt
    ├── tsconfig.json
    └── vite.config.ts

28 directories, 54 files
```

Boot the dev shape:

```console
$ slipfork up
```

```text
✓ [1/7] image     api           cached  20ms
✓ [2/7] image     front         cached  13ms
✓ [3/7] resource  pg            ready  582ms
→ [5/7] setup     pnpm install  running
  ┃ ! Corepack is about to download https://registry.npmjs.org/pnpm/-/pnpm-12.26.0.tgz
→ [4/7] setup     uv sync       running
  ┃ Resolved 18 packages in 4ms
  ┃ Checked 17 packages in 0.56ms
✓ [4/7] setup     uv sync       ready  1.1s
  ┃ Downloading the pnpm 12.26.0 binary for linux-x64...
→ [6/7] start     web           running  @uv run uvicorn app:api --reload --host 0.0.0.0 --port 8000
  ┃ INFO:     Will watch for changes in these directories: ['/project']
  ┃ INFO:     Uvicorn running on http://0.0.0.0:8000 (Press CTRL+C to quit)
  ┃ INFO:     Started reloader process [1] using StatReload
  │ Already up to date
  │ Done in 8ms using pnpm v12.26.0
✓ [5/7] setup     pnpm install  ready  4.1s
  ┃ INFO:     Started server process [3]
  ┃ INFO:     Waiting for application startup.
  ┃ INFO:     Application startup complete.
✓ [6/7] start     web           ready  @uv run uvicorn app:api --reload --host 0.0.0.0 --port 8000  3.5s
→ [7/7] start     front         running  @pnpm exec vite dev --host 0.0.0.0 --port 5173
  │ 4:50:51 PM [vite] (ssr) connected.
  │   VITE v8.4.1  ready in 2210 ms
  │   ➜  Local:   http://localhost:5173/
  │   ➜  Network: http://10.0.2.100:5173/  tap0
✓ [7/7] start     front         ready  @pnpm exec vite dev --host 0.0.0.0 --port 5173  2.8s
✓ Ready -> http://notes.localhost
```

### See the features

List the switches this world boots with:

```console
$ slipfork features
```

```text
   FEATURE  STATE   IMPLIES
●  dev      active
```

The table lists each feature, whether it is active, and what it implies.

!!! note "Philosophy"

    Dev is not a second project; it is a switch on the same one. A feature is on or off per world, so a fork can run dev while its parent runs prod, and the Forkfile stays the single source of truth.

### Turn dev off

Turn dev off to see the production shape. The edit saves to `.slipfork/features.json` and applies on the next boot:

```console
$ slipfork features -dev
```

```text
   FEATURE  STATE     IMPLIES
○  dev      inactive
edits: -dev
next: run `slipfork up` to apply these features
```

Boot again:

```console
$ slipfork up
```

```text
→ [1/4] image     api    running
  ✓  1/10 from     python:3.14-slim  <1ms
  ✓  2/10 copy     --from=ghcr.io/astral-sh/uv:latest /uv /uvx /bin/  <1ms
  ✓  3/10 from     base  <1ms
  ✓  4/10 workdir  /project  <1ms
  ✓  5/10 from     base  <1ms
  ✓  6/10 workdir  /app  <1ms
    · 7/10 copy  <1ms · cloning
    · 7/10 copy  23ms · sealing
    · 7/10 copy  36ms · recording
    · 7/10 copy  37ms · publishing
  ✓  7/10 copy     pyproject.toml uv.lock README.md ./  39ms
    · 8/10 run  <1ms · cloning
  →  8/10 run      uv sync --no-dev --frozen --no-install-project
    ┃ Using CPython 3.14.10 interpreter at: /usr/local/bin/python3
    ┃ Creating virtual environment at: .venv
    ┃ Downloading pydantic-core (2.2MiB)
    ┃ Downloading psycopg-binary (3.7MiB)
    ┃  Downloaded pydantic-core
    ┃  Downloaded psycopg-binary
    ┃ Prepared 16 packages in 276ms
    ┃ Installed 16 packages in 80ms
    ┃  + annotated-doc==0.0.7
    ┃  + annotated-types==0.8.0
    ┃  + anyio==4.16.0
    ┃  + click==8.5.1
    ┃  + fastapi==0.165.2
    ┃  + h11==0.16.0
    ┃  + idna==3.21
    ┃  + opentelemetry-api==1.46.1
    ┃  + psycopg==3.3.9
    ┃  + psycopg-binary==3.3.9
    ┃  + pydantic==2.14.4
    ┃  + pydantic-core==2.50.5
    ┃  + starlette==1.10.0
    ┃  + typing-extensions==4.16.0
    ┃  + typing-inspection==0.4.5
    ┃  + uvicorn==0.56.0
    · 8/10 run  1.3s · sealing
    · 8/10 run  1.3s · recording
    · 8/10 run  1.3s · publishing
  ✓  8/10 run      uv sync --no-dev --frozen --no-install-project  1.3s
    · 9/10 copy  <1ms · cloning
    · 9/10 copy  19ms · sealing
    · 9/10 copy  31ms · recording
    · 9/10 copy  32ms · publishing
  ✓  9/10 copy     . .  33ms
  ✓ 10/10 cmd      uv run --no-sync uvicorn app:api --host 0.0.0.0  <1ms
✓ [1/4] image     api    cached 7 · built 3  1.6s
✓ [2/4] image     front  cached  20ms
✓ [3/4] resource  pg     ready  522ms
→ [4/4] start     web    running
  ┃ INFO:     Started server process [5]
  ┃ INFO:     Waiting for application startup.
  ┃ INFO:     Application startup complete.
  ┃ INFO:     Uvicorn running on http://0.0.0.0:8000 (Press CTRL+C to quit)
✓ [4/4] start     web    ready  6.2s
✓ Ready -> http://notes.localhost
```

Now ask the production stage for the same key:

```console
$ curl -s http://notes.localhost/api/db | jq
```

```text
{
  "version": "PostgreSQL 18.7 (Debian 18.7-1.pgdg13+5) on x86_64-pc-linux-gnu, compiled by gcc (Debian 14.2.0-19) 14.2.0, 64-bit"
}
```

The same key comes back from the production stage, so the answer did not depend on the dev shape. It worked!

What happened is this:

* Slipfork reused steps 1 to 6 and the start command from cache, and built steps 7 to 9: the dependency copy, the locked `uv sync` and the code copy.
* The `.dockerignore` excludes `.venv` and `__pycache__` from the build context, so the image builds its own `.venv`.
* It started `web` with the image's own command and no bind mount.
* It did not start the front, because that service exists only while dev is on.

!!! question "Service crashed?"

    Slipfork's exec verb still runs a command inside a crashed service, so you can look before you restart it. The [CLI reference](../cli.md) lists every verb.

Switches combine in the `on` line: `on dev & mail`, `on !dev` and `on staging | preview` are all valid, and `else` covers the other branch. Don't worry about the full grammar yet; the Forkfile reference lists every form.

!!! warning "`arg` is for build-time values only"

    Use `arg` under an `image` only when the build must embed a value, such as a front-end API URL that the Dockerfile reads through `ARG`. Runtime configuration belongs in `env`, which never reaches a build.

### Put dev back

Reset the switches, then boot dev again:

```console
$ slipfork features reset
```

```text
   FEATURE  STATE   IMPLIES
●  dev      active
next: run `slipfork up` to apply these features
```

```console
$ slipfork up
```

```text
✓ [1/7] image     api           cached  22ms
✓ [2/7] image     front         cached  22ms
✓ [3/7] resource  pg            ready  856ms
→ [5/7] setup     pnpm install  running
  ┃ ! Corepack is about to download https://registry.npmjs.org/pnpm/-/pnpm-12.26.0.tgz
→ [4/7] setup     uv sync       running
  ┃ Resolved 18 packages in 6ms
  ┃ Checked 17 packages in 0.58ms
✓ [4/7] setup     uv sync       ready  1.4s
  ┃ Downloading the pnpm 12.26.0 binary for linux-x64...
→ [6/7] start     web           running  @uv run uvicorn app:api --reload --host 0.0.0.0 --port 8000
  ┃ INFO:     Will watch for changes in these directories: ['/project']
  ┃ INFO:     Uvicorn running on http://0.0.0.0:8000 (Press CTRL+C to quit)
  ┃ INFO:     Started reloader process [1] using StatReload
  ┃ INFO:     Started server process [3]
  ┃ INFO:     Waiting for application startup.
  ┃ INFO:     Application startup complete.
✓ [6/7] start     web           ready  @uv run uvicorn app:api --reload --host 0.0.0.0 --port 8000  3.9s
  │ Already up to date
  │ Done in 6ms using pnpm v12.26.0
✓ [5/7] setup     pnpm install  ready  5.3s
→ [7/7] start     front         running  @pnpm exec vite dev --host 0.0.0.0 --port 5173
  │ 4:51:10 PM [vite] (ssr) connected.
  │   VITE v8.4.1  ready in 2405 ms
  │   ➜  Local:   http://localhost:5173/
  │   ➜  Network: http://10.0.2.100:5173/  tap0
✓ [7/7] start     front         ready  @pnpm exec vite dev --host 0.0.0.0 --port 5173  3.0s
✓ Ready -> http://notes.localhost
```

You now have one Forkfile that builds a dev shape and a production shape, and switches between them. Every world so far has been a single copy.

When you're comfortable with one world in two shapes, read part 5 to fork it and try two changes side by side.
