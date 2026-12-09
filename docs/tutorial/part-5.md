# Writing your first Slipfork world, part 5

This tutorial begins where part 4 left off. In this part we fork the running world, so two changes can run side by side.

## Why not one world?

Two changes in one world share one database, so a schema change from one breaks the other.

## Fork the world

A fork is a copy of a running world: its own checkout under `.forks`, and a snapshot of the parent's data taken when the fork is made. Fork the running world under the name `try-it`:

```console
$ slipfork fork try-it
```

```text
✓ [1/9] fork      snapshot       done  project + world data  409ms
✓ [2/9] git       branch try-it  done  checked out  5ms
✓ [3/9] image     api            cached  19ms
✓ [4/9] image     front          cached  14ms
• [7/9] setup     pnpm install   up to date  <1ms
• [6/9] setup     uv sync        up to date  <1ms
✓ [5/9] resource  pg             ready  523ms
→ [8/9] start     web            running  @uv run uvicorn app:api --reload --host 0.0.0.0 --port 8000
  ┃ INFO:     Will watch for changes in these directories: ['/project']
  ┃ INFO:     Uvicorn running on http://0.0.0.0:8000 (Press CTRL+C to quit)
  ┃ INFO:     Started reloader process [1] using StatReload
  ┃ INFO:     Started server process [3]
  ┃ INFO:     Waiting for application startup.
  ┃ INFO:     Application startup complete.
✓ [8/9] start     web            ready  @uv run uvicorn app:api --reload --host 0.0.0.0 --port 8000  2.7s
→ [9/9] start     front          running  @pnpm exec vite dev --host 0.0.0.0 --port 5173
  │ 4:51:24 PM [vite] (ssr) connected.
  │   VITE v8.4.1  ready in 2944 ms
  │   ➜  Local:   http://localhost:5173/
  │   ➜  Network: http://10.0.2.100:5173/  tap0
✓ [9/9] start     front          ready  @pnpm exec vite dev --host 0.0.0.0 --port 5173  3.4s
✓ try-it (4.1s) -> http://try-it--notes.localhost
```

What happened is this:

* Slipfork took a snapshot of the parent's data.
* It checked out a git branch named `try-it`.
* It created the checkout at `.forks/try-it`.
* It booted the fork as its own world, on its own domain.
* It printed the fork's URL.

The name becomes part of the domain, so keep it readable in a URL. Long names work too.

!!! note "Philosophy"

    A fork's data is a copy-on-write snapshot, so it shares blocks with the parent until one side writes. That is why a fork is ready in seconds, and why a write in one world never shows up in the other.

## Change the fork

Replace the contents of `.forks/try-it/api/app.py` with the following content. The change adds one field to the response, and only this checkout has it:

```python title=".forks/try-it/api/app.py"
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

    # the fork's change: one more field in the response
    return {"version": row[0], "fork": "try-it"}
```

The fork's checkout is mounted into its own pods, so the change reaches only that world. Writes to its database stay in the fork too.

## Ask both worlds

Ask the parent for the field only the fork has, and then ask the fork for it too. `jq .fork` prints that one key, so the parent's answer shows that it has no `fork` key:

```console
# ask the parent, which has not changed
$ curl -s http://notes.localhost/api/db | jq .fork
```

```text
null
```

```console
# ask the fork, which has the new field
$ curl -s http://try-it--notes.localhost/api/db | jq .fork
```

```text
"try-it"
```

The parent answers `null` because it has no `fork` key, and the fork answers `"try-it"`. It worked!

!!! question "Fork not answering?"

    If the fork's answer is still `null`, its reloader has not caught the change yet. Wait a few seconds and run the same command again, and don't edit the file a second time.

### List the project's worlds

Run it inside the project, and it lists this project's world and its fork, with their URLs:

```console
$ slipfork ps
```

```text
● notes   ~/notes
  ├─ http://notes.localhost
  │  ├─ /api  ->  web    running
  │  └─ /     ->  front  running
  └─ support
     └─ postgres 18  pg  running
        └─ app_db

● try-it  ~/notes/.forks/try-it  ← notes
  ├─ http://try-it--notes.localhost
  │  ├─ /api  ->  web    running
  │  └─ /     ->  front  running
  └─ support
     └─ postgres 18  pg  running
        └─ app_db
```

### Stop the parent, drop the fork

Stop the parent when you are done with it. Its data stays for the next boot:

```console
$ slipfork down
```

```text
✓ [1/4] pod      front           stopped  70ms
✓ [2/4] pod      pg              stopped  70ms
✓ [3/4] pod      web             stopped  70ms
✓ [4/4] removed  run subvolumes  done  248ms
✓ Stopped notes (273ms)
```

Drop removes the fork's snapshots and leaves the parent's data alone. This tutorial never commits, so `-f` also discards the fork's uncommitted files:

```console
$ slipfork drop try-it -f
```

```text
✓ [1/2] stop    try-it  done  pods stopped  243ms
✓ [2/2] delete  try-it  done  project + world data  58ms
✓ Dropped try-it (320ms)
```

## What's next?

You have one `notes` world, a fork that ran beside it, and one Forkfile for both.

When you're comfortable with forks, read the [Forkfile reference](../forkfile.md) for resources, routes, hooks and secrets, or the [CLI reference](../cli.md) for every verb.
