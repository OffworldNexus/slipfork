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

- Container builds write root-owned files into your checkout; Slipfork maps the container to your user id, so those files stay yours.
- Every project fights over the same localhost ports; each project gets its own `.localhost` domain.
- The database and the bucket are a separate setup; declare PostgreSQL, Redis or S3 in the Forkfile and they boot with the world.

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
$ uv add granian
```

Replace the placeholder `main.py` that `uv init` wrote with this app. The WSGI server needs a callable, and `main:app` in the Forkfile names it.

```python
# main.py
def app(environ, start_response):
    start_response("200 OK", [("Content-Type", "text/plain; charset=utf-8")])
    return [b"hello from hello\n"]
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

        run: @uv run granian --interface wsgi main:app --host 0.0.0.0 --port $port
    }
}
```

Boot the world from `hello/`. The directory name is the world name, so this world answers on `http://hello.localhost`.

```console
$ slipfork up
```

```console
✓ [1/3] image  hello    cached  323ms
→ [2/3] setup  uv sync  running
  ┃ Using CPython 3.14.10 interpreter at: /usr/local/bin/python3.14
  ┃ Creating virtual environment at: /opt/slipfork/venv
  ┃ Resolved 3 packages in 21ms
  ┃    Building hello @ file:///project
  ┃       Built hello @ file:///project
  ┃ Downloading granian (5.0MiB)
  ┃  Downloaded granian
  ┃ Prepared 3 packages in 390ms
  ┃ Installed 3 packages in 69ms
  ┃  + click==8.5.1
  ┃  + granian==2.8.10
  ┃  + hello==0.1.0 (from file:///project)
✓ [2/3] setup  uv sync  ready  3.7s
→ [3/3] start  web      running  @uv run granian --interface wsgi main:app --host 0.0.0.0 --port 80…
  │ [WARNING] Configuration allows spawning up to 512 Python threads, which seems quite high
  │ compared to the number of CPU cores available. Consider reviewing your configuration and using
  │ `backpressure` to limit the concurrency on the Python interpreter. If this configuration is
  │ intentional, you can safely ignore this message.
  │ [INFO] Websockets are not supported on WSGI, ignoring
  │ [INFO] Starting granian (main PID: 1)
  │ [INFO] Listening at: http://0.0.0.0:8000
  │ [INFO] Spawning worker-1 with PID: 3
  │ [INFO] Started worker-1
✓ [3/3] start  web      ready  @uv run granian --interface wsgi main:app --host 0.0.0.0 --por…  3.5s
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
