# Writing your first Slipfork world, part 2

This tutorial begins where part 1 left off. In this part we add a PostgreSQL database to the world and connect the API to it.

## The database

Let's declare the database before the code that uses it. Replace the contents of `notes/Forkfile` with the following:

```forkfile title="notes/Forkfile"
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

image notes . {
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
✓ [1/4] image     notes    cached  62ms
→ [3/4] setup     uv sync  running
  ┃ Resolved 15 packages in 4ms
  ┃ Checked 15 packages in 0.62ms
✓ [2/4] resource  pg       ready  2.0s
✓ [3/4] setup     uv sync  ready  2.6s
→ [4/4] start     web      running  @uv run uvicorn app:api --host 0.0.0.0 --port 8000
  ┃ INFO:     Started server process [1]
  ┃ INFO:     Waiting for application startup.
  ┃ INFO:     Application startup complete.
  ┃ INFO:     Uvicorn running on http://0.0.0.0:8000 (Press CTRL+C to quit)
✓ [4/4] start     web      ready  @uv run uvicorn app:api --host 0.0.0.0 --port 8000  3.4s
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
● notes  ~/notes
  ├─ http://notes.localhost
  │  └─ /  ->  web  running
  └─ support
     └─ postgres 18  pg  running

# ask PostgreSQL for the database we declared, from inside the pg pod
$ slipfork exec pg -- psql -tA -c 'select current_database();'
postgres
```

`psql` with no database named prints the default, `postgres`; the app connects to `app_db` through `DATABASE_URL`. You run one query here, and the code runs the other.

### Connecting from the API

Now let's use the database from the API. Replace the contents of `notes/app.py` with the following:

```python title="notes/app.py"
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

Add the driver that the endpoint imports:

```console
$ uv add "psycopg[binary]"
```

Boot the world again:

```console
$ slipfork up
```

```text
✓ [1/4] image     notes    cached  19ms
✓ [2/4] resource  pg       ready  509ms
→ [3/4] setup     uv sync  running
  ┃ Resolved 18 packages in 4ms
  ┃    Building notes @ file:///project
  ┃       Built notes @ file:///project
  ┃ Downloading psycopg-binary (3.7MiB)
  ┃  Downloaded psycopg-binary
  ┃ Prepared 3 packages in 233ms
  ┃ Uninstalled 1 package in 0.97ms
  ┃ Installed 3 packages in 61ms
  ┃  ~ notes==0.1.0 (from file:///project)
  ┃  + psycopg==3.3.9
  ┃  + psycopg-binary==3.3.9
✓ [3/4] setup     uv sync  ready  3.9s
→ [4/4] start     web      running  @uv run uvicorn app:api --host 0.0.0.0 --port 8000
  ┃ INFO:     Started server process [1]
  ┃ INFO:     Waiting for application startup.
  ┃ INFO:     Application startup complete.
  ┃ INFO:     Uvicorn running on http://0.0.0.0:8000 (Press CTRL+C to quit)
✓ [4/4] start     web      ready  @uv run uvicorn app:api --host 0.0.0.0 --port 8000  3.7s
✓ Ready -> http://notes.localhost
```

What happened is this:

* Slipfork saw the new code and the new lockfile.
* It re-synced the environment of `web` and restarted it.
* The `pg` pod kept running, and its data stayed where it was.

#### Seeing it work

Ask the API for the `version` key that your query returns. The grep keeps only that key and the start of its PostgreSQL value:

```console
$ curl -s http://notes.localhost/api/db | grep -o '"version":"PostgreSQL'
```

```text
"version":"PostgreSQL
```

You should see `"version":"PostgreSQL` in the output, which came from the database the world started. It worked!

!!! question "Different error?"

    A `500` from `/api/db` means the API started without `DATABASE_URL`. Check that the image block contains `use env common`, then boot the world again.

!!! note "Philosophy"

    A database in Slipfork is a pod like any other, and its data lives in the world's store on Btrfs. A fork takes a copy-on-write snapshot of that data in a moment, which part 5 uses.

### Remember the three-step loop

Every change in this tutorial follows the same loop:

1. Change the Forkfile or the code.
2. Boot the world again.
3. Check the answer with curl.

When you're comfortable with an API that reaches its own database, read part 3 to put a SvelteKit front end on the same domain.
