# Writing your first Slipfork world, part 1

This is part 1 of seven, and we start from an empty directory.

In this part we write a FastAPI service and boot it as a world from one Forkfile.

## What you need

Slipfork must be installed, and `slipfork doctor` must report Ready, as in [the tutorial overview](../tutorial.md). You also need these tools on your `PATH`:

| Tool | Used for | Install |
| :--- | :--- | :--- |
| `uv` | Python 3.14 and the API's dependencies | [the uv guide](https://docs.astral.sh/uv/getting-started/installation/) |
| `git` | the project's repository, which forks branch from | `sudo apt install git` on Debian or Ubuntu |
| `jq` | reading the JSON answers in this tutorial | `sudo apt install jq` on Debian or Ubuntu, `sudo dnf install jq` on Fedora |

## Create the project

### 1. Make the project folder

Create the folder `notes/` and go into it. Every path in this tutorial is relative to this folder, so the commands below run from inside it:

```console
$ mkdir notes
$ cd notes
```

### 2. Make it a git repository

Run `git init` in the project folder. Forks branch from this repository later, so it has to exist before the first boot:

```console
$ git init
```

### 3. Create the API project

Create the API as a uv project named `api`. `--python 3.14` pins the interpreter the API runs on:

```console
$ uv init --python 3.14 api
```

### 4. Add FastAPI and uvicorn

Run `uv add` inside `api/`. It records FastAPI, the web framework, and uvicorn, the server that runs it, in `api/pyproject.toml` and `api/uv.lock`. Nothing in these files knows about Slipfork:

```console
$ cd api
$ uv add fastapi uvicorn
$ cd ..
```

## Write your first service

### 5. Start the app

Create `api/app.py` with these lines. `api = FastAPI()` creates the ASGI app that uvicorn serves as `app:api`, the name the boot command uses later:

```python title="api/app.py"
from fastapi import FastAPI

# the ASGI app that uvicorn serves as app:api
api = FastAPI()
```

### 6. Add the index route

Add this after the `api = FastAPI()` line, with two blank lines in between. `GET /` returns JSON, so the world has an answer to check:

<!-- journey: insert after `api = FastAPI()` -->
```python title="api/app.py"
# GET / returns JSON, so the world has an answer to check
@api.get("/")
def index():
    return {"app": "notes"}
```

The decorator `@api.get("/")` says this function answers `GET /`.

### 7. Name the runtime

Create `api/Dockerfile` with these lines. `python:3.14-slim` is the Python runtime the API runs in:

```dockerfile title="api/Dockerfile"
# the Python runtime for the API, from the image you already know
FROM python:3.14-slim
```

Slipfork reads this file with its own native engine, which builds the image with no Docker daemon. Your Dockerfile keeps its meaning.

### 8. Add uv to the image

Add these two lines after the `FROM` line. uv installs the dependencies and runs the app inside the world:

<!-- journey: insert after `FROM python:3.14-slim` -->
```dockerfile title="api/Dockerfile"
# uv installs the dependencies and runs the app inside the world
COPY --from=ghcr.io/astral-sh/uv:latest /uv /uvx /bin/
```

### 9. Set the working folder

Add these two lines at the end of `api/Dockerfile`. Your live checkout is mounted at this folder inside the world:

<!-- journey: append -->
```dockerfile title="api/Dockerfile"
# your live checkout is mounted here
WORKDIR /project
```

### 10. Declare the world

A world is one running copy of your project: its services, databases and domains, booted from one Forkfile. Create `Forkfile` in the project folder, next to `api/`, with these lines. `# forkfile: 0.1` is the language version, and `image api` builds the Dockerfile in `api/`:

```forkfile title="Forkfile"
# forkfile: 0.1

# an image named api, built from the Dockerfile in the api folder
image api {
    # a service is one process; web is its id
    service web {
        # the public port; the boot command reads it as $port
        port 8000
    }
}
```

### 11. Route the domain to web

Inside `service web`, add these two lines after `port 8000`. Every path on the world domain reaches this service:

<!-- journey: insert after `port 8000` lines `# every path on the world domain reaches this service` to `route /` -->
```forkfile title="Forkfile"
    service web {
        port 8000
        # every path on the world domain reaches this service
        route /
        ...
    }
```

### 12. Give web its boot command

Inside `service web`, add these two lines after `route /`. `@uv` installs the lockfile once per image, then runs uvicorn from it:

<!-- journey: insert after `route /` lines `# @uv installs the lockfile once per image, then runs uvicorn from it` to `run: @uv run uvicorn app:api --host 0.0.0.0 --port $port` -->
```forkfile title="Forkfile"
    service web {
        ...
        # @uv installs the lockfile once per image, then runs uvicorn from it
        run: @uv run uvicorn app:api --host 0.0.0.0 --port $port
        ...
    }
```

!!! info "Why `@uv` and not just `uv`?"

    The `@` is what turns on Slipfork's managed install. Boot shows it as its own `setup uv sync` row, which you will see in step 13, and the step gives you this:

    * It installs from `uv.lock` into the world's own environment, never into your `.venv` ([part 2](part-2.md) explains why).
    * It runs once per image, so every service on that image shares it.
    * It is stamped: an unchanged lockfile shows `up to date` and costs almost nothing, and a changed one re-runs only that step.
    * A fork starts with the install already done ([part 4](part-4.md) shows the `up to date` row).
    * `@uv run uvicorn` then starts the program straight from that environment.

    A plain `uv run` still works in a `run:` line, but it is just a command, with no managed install step and no stamp.

!!! note "Philosophy"

    Your checkout keeps your code, and the world keeps its own environment. Pods install into the world's store, so your `.venv` stays yours and a pod never overwrites it.

### 13. Boot the world

Boot the world from the project folder:

```console
$ slipfork up
```

```text
✓ [1/3] image  api      cached 1 · built 2  6.0s
→ [2/3] setup  uv sync  running
  ┃ ...
✓ [2/3] setup  uv sync  ready  605ms
→ [3/3] start  web      running  @uv run uvicorn app:api --host 0.0.0.0 --port 8000
  ┃ ...
✓ [3/3] start  web      ready  @uv run uvicorn app:api --host 0.0.0.0 --port 8000  1.2s
✓ Ready -> http://notes.localhost
```

The first boot does real work. The `api` row says one step came from the cache and two were built, and the `uv sync` row downloads the packages named in `uv.lock`. A boot with nothing changed is fast, because the image and the install are already cached.

What happened is this:

* Slipfork built the `api` image from the Dockerfile.
* It installed `api/uv.lock` into the world's environment, never into your `.venv`.
* It started `web` on its port and routed the domain to it.
* It printed the URL once the world was ready.

Your code is mounted into the world, but `web` loads it once, when it starts. A code change needs `slipfork restart`, which [part 2](part-2.md) shows. A changed dependency is picked up by the next `slipfork up`, with no image rebuild.

### 14. Boot again

Boot again without changing anything:

```console
$ slipfork up
```

```text
• [1/1] world  notes  up to date  <1ms
✓ Ready -> http://notes.localhost
```

Nothing was downloaded or installed, so the boot only checks that the world is up.

### 15. Ask the world

Ask the world for what your `index` function returns. `jq` prints the JSON answer as readable text:

```console
$ curl -s http://notes.localhost | jq
```

```text
{
  "app": "notes"
}
```

You should see `"app": "notes"` in the answer your `index` function wrote. It worked!

When you're comfortable with a service that runs inside a world, read [part 2](part-2.md) to add the PostgreSQL database that the API will query.

## Check your files

Your project folder should now match these files. The Forkfile and the two `api` files are complete:

```python title="api/app.py"
from fastapi import FastAPI

# the ASGI app that uvicorn serves as app:api
api = FastAPI()


# GET / returns JSON, so the world has an answer to check
@api.get("/")
def index():
    return {"app": "notes"}
```

```dockerfile title="api/Dockerfile"
# the Python runtime for the API, from the image you already know
FROM python:3.14-slim

# uv installs the dependencies and runs the app inside the world
COPY --from=ghcr.io/astral-sh/uv:latest /uv /uvx /bin/

# your live checkout is mounted here
WORKDIR /project
```

```forkfile title="Forkfile"
# forkfile: 0.1

# an image named api, built from the Dockerfile in the api folder
image api {
    # a service is one process; web is its id
    service web {
        # the public port; the boot command reads it as $port
        port 8000
        # every path on the world domain reaches this service
        route /

        # @uv installs the lockfile once per image, then runs uvicorn from it
        run: @uv run uvicorn app:api --host 0.0.0.0 --port $port
    }
}
```
