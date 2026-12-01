---
description: "Slipfork is a cloud in a box: run any project and its infrastructure on your laptop, and let your coding agent fork the whole world with one command."
hide:
  - toc
---

![A barn swallow in flat poster colours](brand/mascot.svg){ align=right width=220 }

# Your cloud environment, locally in a box

Slipfork is Docker Compose with opinions and no Docker. It reads one `Forkfile` and boots your app, databases, caches and buckets behind one `.localhost` domain.

Install once, then boot any project that has a `Forkfile`:

```console
$ curl -fsSL https://offworldnexus.github.io/slipfork/install.sh | sh
$ cd get-started && slipfork up
✓ Ready -> http://get-started.localhost
```

Slipfork skips Docker's usual development hurdles:

- Files written by a container belong to you, not root, because the container maps your user id.
- Every project gets its own `.localhost` domain, so port collisions stop.
- Declare PostgreSQL, Redis or S3 in the `Forkfile` and they boot with the world.

!!! warning "Targeted platform support"

    The project leans on Linux kernel features and the Btrfs file system. On ext4 or XFS,
    [mount a Btrfs workspace image](install.md#on-ext4-or-xfs-mount-a-btrfs-workspace-image-in-your-home-folder)
    first; on other systems, run it in a VM. The target user runs this on a cloud machine, alongside a coding agent.

!!! warning "Pre-1.0"

    The Forkfile and CLI can change between releases; report what breaks in the
    [issue tracker](https://github.com/OffworldNexus/slipfork/issues).

## Getting started

We're going to host a simple Python/WSGI application. Its `Forkfile` looks like this:

```forkfile
# forkfile: 0.1

postgres pg {
    database app_db
}

env common {
    DATABASE_URL = app_db.url
}

image api . {
    arg port = web.port
    use env common

    on dev {
        stage dev
    }

    service web {
        port 4242
        route /

        on dev {
            run: @uv run granian --reload --interface wsgi app:app --host 0.0.0.0 --port $port
        }
    }
}
```

Now create the project:

```console
$ uv init get-started
$ cd get-started
$ uv add granian
```

```python
# app.py
def app(environ, start_response):
    start_response("200 OK", [("Content-Type", "text/plain; charset=utf-8")])
    return [b"hello from get-started\n"]
```

```dockerfile
# Dockerfile
FROM python:3.13-slim AS dev
ARG port
RUN pip install --no-cache-dir uv
WORKDIR /project
```

`WORKDIR /project` is where the `dev` stage bind-mounts your checkout. Save the `Dockerfile`, `Forkfile` and `app.py` in `get-started/`, then:

```console
$ slipfork up
✓ Ready -> http://get-started.localhost
```

The project directory name is the world name, so this world answers on `http://get-started.localhost`.

The [tutorial](tutorial.md) continues from here: a SvelteKit front on the same domain, and forking the running world.
