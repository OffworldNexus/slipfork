# Writing your first Slipfork world, part 2

This tutorial begins where part 1 left off. In this part we add a PostgreSQL database to the world, write an endpoint that is broken on purpose, and find the fix with `slipfork logs` and `slipfork exec`.

## The database

### 1. Declare the database

Add this block above `image api` in `Forkfile`. A pod is one isolated unit of the world, and here it is the database server:

<!-- journey: insert before `image api {` -->
```forkfile title="Forkfile"
# a PostgreSQL 18 pod named pg
postgres pg {
    # a database called app_db inside pg
    database app_db
}
```

### 2. Declare the connection string

Add this block below the `pg` block. Slipfork fills in `DATABASE_URL` once the pod is ready, so the API never starts with an empty connection string:

<!-- journey: insert before `image api {` -->
```forkfile title="Forkfile"
# a reusable group of runtime variables
env common {
    # known once the pg pod is ready
    DATABASE_URL = app_db.url
}
```

### 3. Attach the group to the image

Add these two lines as the first lines inside `image api`, right after `image api {`. The group then reaches every service of the image:

<!-- journey: insert after `image api {` lines `# attach the env group to this image's services` to `use env common` -->
```forkfile title="Forkfile"
image api {
    # attach the env group to this image's services
    use env common
    ...
}
```

!!! note "Philosophy"

    A database in Slipfork is a pod like any other, and its data lives in the world's store on Btrfs.

### 4. Boot the database

Boot the world:

```console
$ slipfork up
```

```text
✓ [1/4] image     api      cached  3ms
→ [2/4] resource  pg       running  initdb
  │ ...
  ┃ ...
✓ [2/4] resource  pg       ready  initdb  182ms
→ [3/4] setup     uv sync  running
  ┃ Resolved 15 packages in 1ms
  ┃ Checked 15 packages in 0.28ms
✓ [3/4] setup     uv sync  ready  219ms
→ [4/4] start     web      running  @uv run uvicorn app:api --host 0.0.0.0 --port 8000
✓ [4/4] start     web      ready  @uv run uvicorn app:api --host 0.0.0.0 --port 8000  653ms
✓ Ready -> http://notes.localhost
```

What happened is this:

* Slipfork created the `pg` pod and started PostgreSQL 18 in it, then created `app_db` inside it.
* It waited until the database was ready, and only then set `DATABASE_URL`.
* It booted `web` with that variable set.

### 5. Look at the world

List what is running in this world:

```console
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

The `app_db` row is the name you pass to `slipfork shell`. Piping a query into `slipfork shell` runs the query and exits:

```console
$ echo 'select current_database()' | slipfork shell app_db
```

```text
 current_database
------------------
 app_db
(1 row)
```

### 6. Add the driver through exec

The API needs a PostgreSQL driver. `slipfork exec` runs a command inside the `api` image's pod. From the `api` folder it picks the `api` image on its own, so `uv add` writes the driver into your `api/pyproject.toml` and `api/uv.lock`, and installs it into the world's environment:

```console
$ cd api
$ slipfork exec -- uv add 'psycopg[binary]'
$ cd ..
```

```text
Resolved 18 packages in 391ms
   Building api @ file:///project
Downloading psycopg-binary (3.7MiB)
 Downloaded psycopg-binary
      Built api @ file:///project
Prepared 3 packages in 236ms
Uninstalled 1 package in 0.49ms
Installed 3 packages in 10ms
 ~ api==0.1.0 (from file:///project)
 + psycopg==3.3.11
 + psycopg-binary==3.3.11
```

The quotes keep zsh from reading `[binary]` as a glob pattern. Run `uv add` through `exec`, not on your host: the driver is built for the image's own Python, and your host `.venv` stays as it was. The running `web` keeps its old code until the next boot, which restarts it with the new lockfile.

### 7. Write the endpoint before `import os`

Add the driver import at the top of `api/app.py`, above `from fastapi import FastAPI`:

<!-- journey: insert before `from fastapi import FastAPI` -->
```python title="api/app.py"
import psycopg
```

Add this endpoint at the end of `api/app.py`. It reads the connection string from the environment and asks PostgreSQL for its version:

<!-- journey: append -->
```python title="api/app.py"
# /api/db runs a query on PostgreSQL through DATABASE_URL, which Slipfork injects
@api.get("/api/db")
def db():
    with psycopg.connect(os.environ["DATABASE_URL"]) as conn:
        row = conn.execute("select version()").fetchone()

    return {"version": row[0]}
```

Leave out `import os` for now. The endpoint uses `os`, so it is broken. The next steps show how the logs and exec find the problem.

### 8. Boot the broken endpoint

Boot the world:

```console
$ slipfork up
```

```text
✓ [1/4] image     api      cached  81ms
✓ [2/4] resource  pg       ready  142ms
→ [3/4] setup     uv sync  running
  ┃ Resolved 18 packages in 1ms
  ┃ Checked 17 packages in 0.25ms
✓ [3/4] setup     uv sync  ready  260ms
→ [4/4] start     web      running  @uv run uvicorn app:api --host 0.0.0.0 --port 8000
✓ [4/4] start     web      ready  @uv run uvicorn app:api --host 0.0.0.0 --port 8000  899ms
✓ Ready -> http://notes.localhost
```

The boot succeeds, because the endpoint runs only when a request arrives. The lockfile changed, so `up` ran the `uv sync` step again and started `web` again. `pg` reported ready on the data already in the world's store.

### 9. Ask the endpoint

```console
$ curl -s -i http://notes.localhost/api/db | head -n 1
```

```text
HTTP/1.1 500 Internal Server Error
```

A `500` means the app raised an error while it answered the request. The logs say what the error was.

### 10. Read the logs

`slipfork logs` prints the recent output of a service. Ask for the last 40 lines of `web`:

```console
$ slipfork logs web --last 40
```

```text
...
web ┃   File "/project/app.py", line 16, in db
web ┃     with psycopg.connect(os.environ["DATABASE_URL"]) as conn:
web ┃                          ^^
web ┃ NameError: name 'os' is not defined. Did you forget to import 'os'?
```

The last line names the error: `os` is not defined. The `File "/project/app.py", line 16` line, three lines above it, gives the file and the line. `/project` is your `api` folder inside the pod.

### 11. Follow the logs

`slipfork logs -f` keeps the stream open. It first shows the last 20 lines, then every new line as it arrives. Start it in one terminal:

<!-- journey: follow until `NameError: name 'os' is not defined` -->
```console
$ slipfork logs -f web
```

Then send the request again from a second terminal:

```console
$ curl -s -o /dev/null http://notes.localhost/api/db
```

The followed stream shows the new request and its error, as an excerpt:

```text
web │ INFO:     127.0.0.1:0 - "GET /api/db HTTP/1.1" 500 Internal Server Error
web ┃ ERROR:    Exception in ASGI application
...
web ┃   File "/project/app.py", line 16, in db
web ┃     with psycopg.connect(os.environ["DATABASE_URL"]) as conn:
web ┃                          ^^
web ┃ NameError: name 'os' is not defined. Did you forget to import 'os'?
```

Stop the stream with Ctrl+C.

### 12. Run the code fresh with exec

`slipfork exec` runs one command in the `api` pod. From the `api` folder it picks the `api` image on its own. This command imports the app and calls the endpoint's function directly:

<!-- journey: expect-fail `import app; app.db()` -->
```console
$ cd api
$ slipfork exec -- uv run python -c 'import app; app.db()'
$ cd ..
```

```text
Traceback (most recent call last):
  File "<string>", line 1, in <module>
    import app; app.db()
                ~~~~~~^^
  File "/project/app.py", line 16, in db
    with psycopg.connect(os.environ["DATABASE_URL"]) as conn:
                         ^^
NameError: name 'os' is not defined. Did you forget to import 'os'?
```

`exec` starts a new process in the pod. That process reads `app.py` from disk, so it shows what the code does now, not what the running server loaded when it started.

### 13. Add the import

Add this line as the first line of `api/app.py`, with a blank line after it, above `import psycopg`:

<!-- journey: insert before `import psycopg` -->
```python title="api/app.py"
import os
```

### 14. Boot: up answers up to date

Boot the world:

```console
$ slipfork up
```

```text
• [1/1] world  notes  up to date  <1ms
✓ Ready -> http://notes.localhost
```

Nothing in the lockfile or the Forkfile changed, so `up` only checks that the world is healthy. The running `web` still has the old code loaded, so the endpoint still answers `500`:

```console
$ curl -s -i http://notes.localhost/api/db | head -n 1
```

```text
HTTP/1.1 500 Internal Server Error
```

### 15. Restart the world

A code change needs a restart, so that `web` loads the new file:

```console
$ slipfork restart
```

```text
✓ [1/1] restarting  notes    restarted  310ms
✓ start     pg       running  78ms
✓ [4/4] start     web      running  310ms
✓ Restarted notes (2 pods)
```

With no target, `restart` restarts every pod of the world, here `pg` and `web`. Ask the endpoint again:

```console
$ curl -s http://notes.localhost/api/db | jq
```

```text
{
  "version": "PostgreSQL 18.7 (Debian 18.7-1.pgdg13+5) on x86_64-pc-linux-gnu, compiled by gcc (Debian 14.2.0-19) 14.2.0, 64-bit"
}
```

You should see a `version` key whose value starts with `PostgreSQL`, which came from the database the world started. It worked!

### Remember the loop

Every change in this tutorial follows the same loop:

1. Change the Forkfile or the code.
2. Run `slipfork up`. If it says `up to date` after a code change, run `slipfork restart`.
3. Check the answer with `curl` and `jq`, and read `slipfork logs` when it is wrong.

## Check your files

Your project should now match these two files. Both are complete:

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

# an image named api, built from the Dockerfile in the api folder
image api {
    # attach the env group to this image's services
    use env common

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

```python title="api/app.py"
import os

import psycopg
from fastapi import FastAPI

# the ASGI app that uvicorn serves as app:api
api = FastAPI()


# GET / returns JSON, so the world has an answer to check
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

When you're comfortable with an API that reaches its own database, read [part 3](part-3.md) to put a SvelteKit front end on the same domain.
