# Writing your first Slipfork world, part 2

This tutorial begins where part 1 left off. In this part we add a PostgreSQL database to the world and connect the API to it.

## The database

Let's declare the database before the code that uses it. Replace the contents of `Forkfile` with the following:

```forkfile title="Forkfile"
# forkfile: 0.1

# a PostgreSQL 18 pod named pg
postgres pg {
    # a database called app_db inside pg
    database app_db
}

# a reusable group of runtime variables
env common {
    # known once the pg pod is ready
    DATABASE_URL = app_db.url
}

image api {
    # attach the env group to this image's services
    use env common

    service web {
        port 8000
        route /

        # @uv installs the lockfile once per image, then runs uvicorn from it
        run: @uv run uvicorn app:api --host 0.0.0.0 --port $port
    }
}
```

A pod is one isolated unit of the world, and here it is the database server. Slipfork creates the pod, waits until it is ready, and only then fills in its URL, so the API never starts with an empty connection string.

Boot the world:

```console
$ slipfork up
```

```text
✓ [1/4] image     api      cached  13ms
✓ [2/4] resource  pg       ready  768ms
→ [3/4] setup     uv sync  running
  ┃ Resolved 15 packages in 4ms
  ┃ Checked 15 packages in 0.64ms
✓ [3/4] setup     uv sync  ready  1.2s
→ [4/4] start     web      running  @uv run uvicorn app:api --host 0.0.0.0 --port 8000
  ┃ INFO:     Started server process [1]
  ┃ INFO:     Waiting for application startup.
  ┃ INFO:     Application startup complete.
  ┃ INFO:     Uvicorn running on http://0.0.0.0:8000 (Press CTRL+C to quit)
✓ [4/4] start     web      ready  @uv run uvicorn app:api --host 0.0.0.0 --port 8000  2.8s
✓ Ready -> http://notes.localhost
```

What happened is this:

* Slipfork created the `pg` pod and started PostgreSQL 18 inside it.
* It created `app_db` inside the pod.
* It set `DATABASE_URL` once the pod was ready.
* It booted `web` with that variable set.

Now let's look at the world. Each command below is preceded by a comment that says what we're checking:

```console
# list what is running in this world
$ slipfork ps
```

```text
● notes  ~/notes
  ├─ http://notes.localhost
  │  └─ /  ->  web  running
  └─ support
     └─ postgres 18  pg  running
        └─ app_db
```

The `app_db` row is the name you pass to `slipfork shell`, as the next command does.

```console
# ask the app_db database a question from its own shell
$ echo 'select current_database()' | slipfork shell app_db
```

```text
 current_database
------------------
 app_db
(1 row)
```

`slipfork shell` gives an interactive shell on the database, and piping a query into it runs the query and exits. The app connects to `app_db` through `DATABASE_URL`, and you ran one query here while the code runs the other.

### Connecting from the API

Now let's use the database from the API. Replace the contents of `api/app.py` with the following:

```python title="api/app.py"
import os

import psycopg
from fastapi import FastAPI

# the ASGI app that uvicorn serves as app:api
api = FastAPI()


@api.get("/")
def index():
    return {"app": "notes"}


# /api/db runs a query on PostgreSQL through DATABASE_URL, which Slipfork injects
@api.get("/api/db")
def db():
    with psycopg.connect(os.environ["DATABASE_URL"]) as conn:
        row = conn.execute("select version()").fetchone()

    return {"version": row[0]}
```

The endpoint reads `DATABASE_URL` from the environment and opens a connection with psycopg, the PostgreSQL driver. The code never names a host or a password, because Slipfork injects the URL when the world boots.

Add the driver that the endpoint imports. `slipfork exec` runs a command inside the world, and from the `api` folder it picks the `api` image on its own:

```console
$ cd api
$ slipfork exec -- uv add 'psycopg[binary]'
$ cd ..
```

```text
Resolved 18 packages in 418ms
   Building api @ file:///project
      Built api @ file:///project
Downloading psycopg-binary (3.7MiB)
 Downloaded psycopg-binary
Prepared 3 packages in 89ms
Uninstalled 1 package in 1ms
Installed 3 packages in 36ms
 ~ api==0.1.0 (from file:///project)
 + psycopg==3.3.9
 + psycopg-binary==3.3.9
```

`uv add` wrote `psycopg[binary]` into `api/pyproject.toml` and `api/uv.lock` in your checkout, and installed the driver once, into the world's own environment. The quotes keep zsh from reading `[binary]` as a glob pattern.

The running `web` still serves the old code until the next step restarts it.

!!! info "Why not a host `uv add`?"

    As [part 1](part-1.md#declare-the-world) said, the world keeps its own environment: Slipfork maintains a separate virtual environment in a separate location, `/opt/slipfork/venv` inside the pods, stored in the world's own store on Btrfs. It never touches the `.venv` in your project.

    The pod runs the image's own Python and libc, so wheels built for your host would not work there, and a pod can never break the environment that your editor and tests use. A fork clones the world's environment copy-on-write, so forks do not install again.

    So the driver is never installed twice: `slipfork exec -- uv add` edits `pyproject.toml` and `uv.lock` in your checkout and installs into the world's environment once, and the `.venv` on your host stays as it was.

Boot the world again:

```console
$ slipfork up
```

```text
✓ [1/4] image     api      cached  13ms
✓ [2/4] resource  pg       ready  518ms
→ [3/4] setup     uv sync  running
  ┃ Resolved 18 packages in 4ms
  ┃ Checked 17 packages in 0.55ms
✓ [3/4] setup     uv sync  ready  1.0s
→ [4/4] start     web      running  @uv run uvicorn app:api --host 0.0.0.0 --port 8000
  ┃ INFO:     Started server process [1]
  ┃ INFO:     Waiting for application startup.
  ┃ INFO:     Application startup complete.
  ┃ INFO:     Uvicorn running on http://0.0.0.0:8000 (Press CTRL+C to quit)
✓ [4/4] start     web      ready  @uv run uvicorn app:api --host 0.0.0.0 --port 8000  3.8s
✓ Ready -> http://notes.localhost
```

What happened is this:

* Slipfork saw the new code and the new lockfile.
* The setup step found the driver already installed in the world's environment, so it installed nothing.
* It restarted `web`, which now loads `api/app.py` with `psycopg`.
* The `pg` pod kept running, and its data stayed where it was.

#### Seeing it work

Ask the API for the `version` key that your query returns. `jq` prints the whole answer, with the PostgreSQL version in it:

```console
$ curl -s http://notes.localhost/api/db | jq
```

```text
{
  "version": "PostgreSQL 18.7 (Debian 18.7-1.pgdg13+5) on x86_64-pc-linux-gnu, compiled by gcc (Debian 14.2.0-19) 14.2.0, 64-bit"
}
```

You should see a `version` key whose value starts with `PostgreSQL`, which came from the database the world started. It worked!

!!! question "Different error?"

    A `500` from `/api/db` means the API started without `DATABASE_URL`. Check that the image block contains `use env common`, then boot the world again.

!!! note "Philosophy"

    A database in Slipfork is a pod like any other, and its data lives in the world's store on Btrfs. A fork takes a copy-on-write snapshot of that data in a moment, which part 5 uses.

### Remember the three-step loop

Every change in this tutorial follows the same loop:

1. Change the Forkfile or the code.
2. Boot the world again.
3. Check the answer with `curl` and `jq`.

When you're comfortable with an API that reaches its own database, read part 3 to put a SvelteKit front end on the same domain.
