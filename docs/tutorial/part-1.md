# Writing your first Slipfork world, part 1

Let's learn by example.

Throughout this tutorial we'll build `notes`, a small app with a FastAPI back end, a PostgreSQL database and a SvelteKit front end. We'll boot all three as one world, then fork that world so two changes can run side by side.

In this tutorial we'll cover:

* the FastAPI back end, in part 1;
* the PostgreSQL database, in part 2;
* the SvelteKit front end, in part 3;
* the dev and prod shapes, with features, in part 4;
* a fork for a second change, in part 5.

## Before you begin

We'll assume you have Slipfork installed already. You can tell it's installed by running:

```console
$ slipfork doctor
```

```text
✓ Ready
  ✓  Storage     ~ · on Btrfs · instant copy-on-write forks ready
  ✓  Containers  crun 1.14.1 · rootless container sandboxing enabled
  ✓  Daemon      running · background user service active
  ✓  Domains     http://*.localhost · local domain routing active
```

The check above reports Ready when every check passes, and a count of issues when one fails.

If Slipfork isn't installed, the shell can't find the command at all. We empty the search path to show you that error:

```console
$ env PATH=/nonexistent slipfork doctor
```

```text
env: ‘slipfork’: No such file or directory
```

!!! warning "Not on Btrfs?"

    Every world lives on Btrfs, so check the file system of the directory you work in:

    ```console
    $ findmnt -no FSTYPE -T .
    ```

    ```text
    btrfs
    ```

    Anything other than `btrfs` means worlds have nowhere to live. On ext4 or XFS, mount a Btrfs workspace image first; the [workspace recipe](../install.md#only-on-ext4-or-xfs-mount-a-btrfs-workspace-image) on the install page does it.

## Creating the project

Let's start with plain code, the way you would without Slipfork. Create a project named `notes` and add FastAPI and uvicorn to it:

```console
$ uv init --python 3.14 notes
$ cd notes
$ uv add fastapi uvicorn
```

uv writes `pyproject.toml` and `uv.lock`, and uv add records FastAPI and uvicorn in them. Nothing in these files knows about Slipfork.

## Write your first service

Now that the project exists, let's write the API. Create a file `notes/app.py` with the following content:

```python title="notes/app.py"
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
$ uv run uvicorn app:api
```

Stop it with Ctrl+C once it answers. A laptop is not a world, though, so the rest of this part puts the API inside one.

## Describe its runtime

Let's give the API the image it runs in. Create a file `notes/Dockerfile` with the following content:

```dockerfile title="notes/Dockerfile"
# the Python runtime for the API, from the image you already know
FROM python:3.14-slim

# uv installs the dependencies and runs the app inside the world
COPY --from=ghcr.io/astral-sh/uv:latest /uv /uvx /bin/

# your live checkout is mounted here
WORKDIR /project
```

Slipfork reads this file with its own native engine, which builds the image with no Docker daemon. The processes then run natively under crun on Btrfs, so the Dockerfile you already know keeps its meaning.

## Declare the world

A world is one running copy of your project: its services, databases and domains, booted from one Forkfile. Create a file `notes/Forkfile` with the following content:

```forkfile title="notes/Forkfile"
# forkfile: 0.1

# an image named notes, built from the Dockerfile in this directory
image notes . {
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

The `image` block builds the Dockerfile in its folder, and `service web` is the one process the world runs. The `@uv` prequel is a step that runs once before the boot command, so a new dependency needs a restart, not a rebuild.

Your project should now look like:

```text
notes
├── .gitignore
├── .python-version
├── Dockerfile
├── Forkfile
├── README.md
├── app.py
├── pyproject.toml
├── src
│   └── notes
│       └── __init__.py
└── uv.lock

3 directories, 9 files
```

Ignore the `src` folder for now: uv writes it as a placeholder, and nothing imports it. Don't worry about every keyword in the Forkfile yet; part 4 covers the switches, and the Forkfile reference covers the rest.

!!! info "What each file does"

    Slipfork builds the image with its own native engine, with no Docker daemon. The Dockerfile says what the machine needs, and the Forkfile says how the world runs: its services, ports and routes.

!!! note "Philosophy"

    Your checkout keeps your code, and the world keeps its own environment. Pods install into the world's store, so your `.venv` stays yours and a pod never overwrites it.

## Boot the world

Now that the Forkfile declares the world, boot it:

```console
$ slipfork up
```

```text
✓ [1/3] image  notes    cached  24ms
→ [2/3] setup  uv sync  running
  ┃ Using CPython 3.14.10 interpreter at: /usr/local/bin/python3.14
  ┃ Creating virtual environment at: /opt/slipfork/venv
  ┃ Resolved 15 packages in 3ms
  ┃    Building notes @ file:///project
  ┃       Built notes @ file:///project
  ┃ Downloading pydantic-core (2.2MiB)
  ┃  Downloaded pydantic-core
  ┃ Prepared 15 packages in 244ms
  ┃ Installed 15 packages in 47ms
  ┃  + annotated-doc==0.0.7
  ┃  + annotated-types==0.8.0
  ┃  + anyio==4.16.0
  ┃  + click==8.5.1
  ┃  + fastapi==0.165.1
  ┃  + h11==0.16.0
  ┃  + idna==3.21
  ┃  + notes==0.1.0 (from file:///project)
  ┃  + opentelemetry-api==1.45.3
  ┃  + pydantic==2.14.4
  ┃  + pydantic-core==2.50.5
  ┃  + starlette==1.10.0
  ┃  + typing-extensions==4.16.0
  ┃  + typing-inspection==0.4.5
  ┃  + uvicorn==0.55.0
✓ [2/3] setup  uv sync  ready  2.8s
→ [3/3] start  web      running  @uv run uvicorn app:api --host 0.0.0.0 --port 8000
  ┃ INFO:     Started server process [1]
  ┃ INFO:     Waiting for application startup.
  ┃ INFO:     Application startup complete.
  ┃ INFO:     Uvicorn running on http://0.0.0.0:8000 (Press CTRL+C to quit)
✓ [3/3] start  web      ready  @uv run uvicorn app:api --host 0.0.0.0 --port 8000  4.7s
✓ Ready -> http://notes.localhost
```

What happened is this:

* Slipfork used the cached `notes` image.
* It installed the lockfile into the world's environment, once for the image.
* It started `web` on its port and routed the domain to it.
* It printed the URL once the world was ready.

Edits in your checkout reach the world at once, because the checkout is mounted at its `WORKDIR`. A new dependency needs a restart, not an image rebuild.

Ask the world for the key your `index` function returns. The grep keeps only that key:

```console
$ curl -s http://notes.localhost | grep -o '"app":"notes"'
```

```text
"app":"notes"
```

You should see `"app":"notes"` in the output, the answer your `index` function wrote. It worked!

When you're comfortable with a service that runs inside a world, read part 2 to add the PostgreSQL database that the API will query.
