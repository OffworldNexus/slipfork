# Writing your first Slipfork world, part 4

This tutorial begins where part 3 left off. In this part we fork the running world, so two changes can run side by side.

## Why not one world?

Two changes in one world share one database, so a schema change from one breaks the other. A fork gives the second change its own checkout, its own pods and its own copy of the data.

## Fork the world

### 1. Fork the running world

Fork the world under the name `try-it`. The fork boots while `notes` keeps running. Each step's state row is shown, from `running` to `ready`, and the server and Vite log lines are left out:

```console
$ slipfork fork try-it
```

```text
✓ [1/9] fork      snapshot       done  project + world data  63ms
✓ [2/9] git       branch try-it  done  checked out  3ms
✓ [3/9] image     api            cached  3ms
✓ [4/9] image     front          cached  2ms
• [6/9] setup     uv sync        up to date  <1ms
• [7/9] setup     pnpm install   up to date  <1ms
✓ [5/9] resource  pg             ready  120ms
→ [8/9] start     web            running  @uv run uvicorn app:api --host 0.0.0.0 --port 8000
✓ [8/9] start     web            ready  @uv run uvicorn app:api --host 0.0.0.0 --port 8000  522ms
→ [9/9] start     front          running  @pnpm exec vite dev --host 0.0.0.0 --port 5173
✓ [9/9] start     front          ready  @pnpm exec vite dev --host 0.0.0.0 --port 5173  908ms
✓ try-it (1.1s) -> http://try-it--notes.localhost
```

What happened is this:

* Slipfork took a snapshot of the parent's data.
* It checked out a git branch named `try-it`, and created the checkout at `.forks/try-it`.
* It booted the fork as its own world, on its own domain.

The fork's `up to date` rows show that the dependencies came from the parent, so the fork did not install them again.

!!! note "Philosophy"

    A fork's data is a copy-on-write snapshot, so it shares blocks with the parent until one side writes. That is why a fork is ready in seconds, and why a write in one world never shows up in the other.

## Change the fork

### 2. Add a field in the fork

In the fork's `.forks/try-it/api/app.py`, find the `return` line at the end of `db`. It reads `return {"version": row[0]}`. Replace that line with these two lines, which add one field to the response:

<!-- journey: replace `return {"version": row[0]}` -->
```python title=".forks/try-it/api/app.py"
    # the fork's change: one more field in the response
    return {"version": row[0], "fork": "try-it"}
```

The change is in the fork's checkout only. The parent's `api/app.py` still has the old line.

### 3. Restart the fork

The API does not reload its code yet, because part 5 adds the reloader. The fork's `web` service loaded `app.py` before your edit, so restart the fork to load the change:

```console
$ slipfork restart try-it
```

```text
✓ [1/1] restarting  try-it--notes  restarted  755ms
✓ [6/7] start     web           running  445ms
✓ Restarted try-it--notes (3 pods)
```

!!! question "The fork still answers `null`?"

    You skipped the restart. The fork's `web` service keeps the code it loaded at boot, so the edit only shows after `slipfork restart try-it`.

### 4. Ask both worlds

Ask the parent for the field only the fork has. `jq .fork` prints that one key:

```console
$ curl -s http://notes.localhost/api/db | jq .fork
```

```text
null
```

Ask the fork for the same key:

```console
$ curl -s http://try-it--notes.localhost/api/db | jq .fork
```

```text
"try-it"
```

The parent answers `null` because it has no `fork` key, and the fork answers `"try-it"`. The two worlds run side by side with different code and the same database schema.

### 5. List the project's worlds

Run `slipfork ps` inside the project. It lists the parent and its fork, with their URLs:

```console
$ slipfork ps
```

```text
● notes  ~/notes
  ├─ http://notes.localhost
  │  ├─ /api  ->  web    running
  │  └─ /     ->  front  running
  └─ support
     └─ postgres 18  pg  running
        └─ app_db

● try-it     ~/notes/.forks/try-it  ← notes
  ├─ http://try-it--notes.localhost
  │  ├─ /api  ->  web    running
  │  └─ /     ->  front  running
  └─ support
     └─ postgres 18  pg  running
        └─ app_db
```

### 6. Drop the fork

Try to drop the fork without a flag:

<!-- journey: expect-fail `slipfork drop try-it` -->
```console
$ slipfork drop try-it
```

```text
error: fork `try-it` has uncommitted changes
next: slipfork drop try-it -f
```

This tutorial never commits, so the fork's edit counts as uncommitted, and Slipfork refuses to drop it. Add `-f`:

```console
$ slipfork drop try-it -f
```

```text
✓ [1/2] stop    try-it  done  pods stopped  110ms
✓ [2/2] delete  try-it  done  project + world data  43ms
✓ Dropped try-it (155ms)
```

`-f` discards only the fork's uncommitted files, and deletes the fork's own data. The parent's checkout and its data stay as they were.

## What's next?

You have one `notes` world and a fork that ran beside it. In [part 5](part-5.md) you build a production stage for the API and switch between the two shapes with features.
