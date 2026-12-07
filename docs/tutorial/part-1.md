# Writing your first Slipfork world, part 1

This is part 1 of five, and we start from an empty directory.

In this part we write a FastAPI service and boot it as a world from one Forkfile.

## What you need

Slipfork must be installed, and `slipfork doctor` must report Ready, as in [the tutorial overview](../tutorial.md). You also need these tools on your `PATH`:

| Tool | Used for | Install |
| :--- | :--- | :--- |
| `uv` | Python 3.14 and the API's dependencies | [the uv guide](https://docs.astral.sh/uv/getting-started/installation/) |
| `git` | the project's repository, which forks branch from | `sudo apt install git` on Debian or Ubuntu |
| `jq` | reading the JSON answers in this tutorial | `sudo apt install jq` on Debian or Ubuntu, `sudo dnf install jq` on Fedora |

## Creating the project

Let's start with plain code, the way you would without Slipfork. Create the project folder `notes/` and go into it:

```console
$ mkdir notes
$ cd notes
```

Every path in this tutorial is relative to this folder.

The project is a git repository, so forks can branch from it. The API is a uv project named `api`, with FastAPI and uvicorn added to it:

```console
$ git init
$ uv init --python 3.14 api
$ cd api
$ uv add fastapi uvicorn
$ cd ..
```

uv writes `api/pyproject.toml` and `api/uv.lock`, and `uv add` records FastAPI and uvicorn in them. Nothing in these files knows about Slipfork.

## Write your first service

Now that the project exists, let's write the API. Create a file `api/app.py` with the following content:

```python title="api/app.py"
from fastapi import FastAPI

# the ASGI app that uvicorn serves as app:api
api = FastAPI()


# GET / returns JSON, so the world has an answer to check
@api.get("/")
def index():
    return {"app": "notes"}
```

A FastAPI app is an object that maps URLs to Python functions. uvicorn is the server that listens on a port and calls that object; `app:api` names the module `app` and the object `api` inside it.

You can already run it on your laptop:

```console
$ cd api
$ uv run uvicorn app:api
```

Stop it with Ctrl+C once it answers, then `cd ..` back to the project folder. A laptop is not a world, though, so the rest of this part puts the API inside one.

## Describe its runtime

Let's give the API the image it runs in. Create a file `api/Dockerfile` with the following content:

```dockerfile title="api/Dockerfile"
# the Python runtime for the API, from the image you already know
FROM python:3.14-slim

# uv installs the dependencies and runs the app inside the world
COPY --from=ghcr.io/astral-sh/uv:latest /uv /uvx /bin/

# your live checkout is mounted here
WORKDIR /project
```

Slipfork reads this file with its own native engine, which builds the image with no Docker daemon. The processes then run natively under crun on Btrfs, so the Dockerfile you already know keeps its meaning.

## Declare the world

A world is one running copy of your project: its services, databases and domains, booted from one Forkfile. Create a file `Forkfile` in the project folder with the following content:

```forkfile title="Forkfile"
# forkfile: 0.1

# an image named api, built from the Dockerfile in the api folder
image api api {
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

The `image api api` block builds the Dockerfile in `api/`, and `service web` is the one process the world runs. The `@uv` step runs once before the boot command, so a new dependency needs a restart, not a rebuild.

!!! info "Why `@uv` and not just `uv`?"

    The `@` is what turns on Slipfork's managed install. Boot shows it as its own `setup uv sync` row, which you will see in a moment, and the step gives you this:

    * It installs from `uv.lock` into the world's own environment, never into your `.venv` ([part 2](part-2.md) explains why).
    * It runs once per image, so every service on that image shares it.
    * It is stamped: an unchanged lockfile shows `up to date` and costs almost nothing, and a changed one re-runs only that step.
    * A fork starts with the install already done ([part 5](part-5.md) shows the `up to date` row).
    * `@uv run uvicorn` then starts the program straight from that environment.

    A plain `uv run` still works in a `run:` line, but it is just a command, with no managed install step and no stamp.

    The `@` is not specific to uv. Slipfork manages `@uv`, `@poetry`, `@pnpm`, `@npm`, `@yarn`, `@bun`, `@composer`, `@bundle`, `@go` and `@cargo` the same way, and part 3 uses `@pnpm` for the front.

Your project should now look like:

```text
notes
├── Forkfile
└── api
    ├── .python-version
    ├── Dockerfile
    ├── README.md
    ├── app.py
    ├── pyproject.toml
    ├── src
    │   └── api
    │       └── __init__.py
    └── uv.lock

4 directories, 8 files
```

Ignore the `src` folder for now: uv writes it as a placeholder, and nothing imports it. Don't worry about every keyword in the Forkfile yet; part 4 covers the switches, and the Forkfile reference covers the rest.

!!! info "What each file does"

    Slipfork builds the image with its own native engine, with no Docker daemon. The Dockerfile says what the machine needs, and the Forkfile says how the world runs: its services, ports and routes.

!!! note "Philosophy"

    Your checkout keeps your code, and the world keeps its own environment. Pods install into the world's store, so your `.venv` stays yours and a pod never overwrites it.

## Boot the world

Now that the Forkfile declares the world, boot it from the project folder:

```console
$ slipfork up
```

```text
✓ [1/3] image  api      cached  13ms
→ [2/3] setup  uv sync  running
  ┃ Using CPython 3.14.10 interpreter at: /usr/local/bin/python3.14
  ┃ Creating virtual environment at: /opt/slipfork/venv
  ┃ Resolved 15 packages in 4ms
  ┃    Building api @ file:///project
  ┃       Built api @ file:///project
  ┃ Downloading pydantic-core (2.2MiB)
  ┃  Downloaded pydantic-core
  ┃ Prepared 15 packages in 224ms
  ┃ Installed 15 packages in 164ms
  ┃  + annotated-doc==0.0.7
  ┃  + annotated-types==0.8.0
  ┃  + anyio==4.16.0
  ┃  + api==0.1.0 (from file:///project)
  ┃  + click==8.5.1
  ┃  + fastapi==0.165.2
  ┃  + h11==0.16.0
  ┃  + idna==3.21
  ┃  + opentelemetry-api==1.46.1
  ┃  + pydantic==2.14.4
  ┃  + pydantic-core==2.50.5
  ┃  + starlette==1.10.0
  ┃  + typing-extensions==4.16.0
  ┃  + typing-inspection==0.4.5
  ┃  + uvicorn==0.56.0
✓ [2/3] setup  uv sync  ready  1.3s
→ [3/3] start  web      running  @uv run uvicorn app:api --host 0.0.0.0 --port 8000
  ┃ INFO:     Started server process [1]
  ┃ INFO:     Waiting for application startup.
  ┃ INFO:     Application startup complete.
  ┃ INFO:     Uvicorn running on http://0.0.0.0:8000 (Press CTRL+C to quit)
✓ [3/3] start  web      ready  @uv run uvicorn app:api --host 0.0.0.0 --port 8000  4.5s
✓ Ready -> http://notes.localhost
```

What happened is this:

* Slipfork used the cached `api` image.
* It installed the lockfile into the world's environment, once for the image.
* It started `web` on its port and routed the domain to it.
* It printed the URL once the world was ready.

Edits in your checkout reach the world at once, because the checkout is mounted at its `WORKDIR`. A new dependency needs a restart, not an image rebuild.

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

When you're comfortable with a service that runs inside a world, read part 2 to add the PostgreSQL database that the API will query.
