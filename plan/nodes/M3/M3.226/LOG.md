# Log M3.226

## 2026-12-02T20:27 [conductor]

created (task) Tutorial steps 2-5 live run from a clean directory

## 2026-12-02T20:27 [conductor]

status ready -> active

## 2026-12-02 [doc-writer] live run of docs/tutorial.md steps 1-5 on the droplet

Setup: `tools/do_vm.py sync` at HEAD 928b33c (exit 0). The droplet had no `uv`, `node`, `npx` or `pnpm`
for the `slipfork` user; installed uv 0.13.12, Node v22.23.5 and pnpm (corepack) under `~/.local`.
Shared daemon: the stale `hello` row (`/var/tmp/m3225-k7q2/mnt/run2/hello`) made the first `up`
adopt the name and fail on a non-Btrfs store (see CLI defect 1). Private run: bind-mounted
`/home/slipfork/m3226-ws` (btrfs, private `.slipfork-store`), `XDG_STATE_HOME`/`XDG_DATA_HOME` under it,
runtime `/run/user/1000`, shared user unit stopped for the run (its `daemon.sock` owns the `:80` handoff).

| # | Command (as the tutorial writes it) | Observed | Result |
|---|---|---|---|
| 1a | `uv init --python 3.13 hello`; `cd hello`; `uv add fastapi uvicorn` | `Initialized project hello`; 15 packages installed; `uv init` made a `src/hello/` layout | pass |
| 1b | `uv run uvicorn app:api` (stopped after `/`) | `curl /` -> `{"hello":"world"}` | pass |
| 1c | `slipfork up` (Forkfile + Dockerfile as written) | `image hello` cached, `uv sync` ready, `web ready`; `✓ Ready -> http://hello.localhost`; `curl /` -> `{"hello":"world"}` | pass (after private env; shared env: FAIL, defect 1) |
| 2 | Forkfile with `postgres pg`/`env common`; append `/api/db`; `uv add "psycopg[binary]"`; `slipfork up`; `curl /api/db` | `pg ready 2.8s`; `✓ Ready`; `{"version":"PostgreSQL 18.7 (Debian …"}` | pass |
| 3a | `npx sv create front` | `sv@1.7.1` prompts: template, TypeScript, add-ons, package manager; chose SvelteKit minimal, TS, none, pnpm; `✓ You're all set!`, `front/pnpm-lock.yaml` written | pass (answered the clack prompts through a pexpect driver; the command itself is verbatim) |
| 3b | `pnpm --dir front install` | `Already up to date`, `Done in 6ms using pnpm v12.25.1` | pass |
| 3c | `slipfork up` (front Dockerfile + 2-image Forkfile) | `frontend` built; `pg ready`; `web ready`; `front ready` on 5173; `✓ Ready`; `curl /` -> HTML 200; `curl /api/db` OK; status tree shows `/api -> web`, `/ -> front` | pass (boot warns `modules directory … has to be recreated. Unexpected store location` for the host-installed `node_modules`; not a failure) |
| 4a | `slipfork fork try-it` | `✓ try-it (5.6s) -> http://try-it--hello.localhost`; `.forks/try-it` present; fork `/api/db` OK | pass |
| 4b | `slipfork status` | parent and fork rows, both running, `← hello` on the fork | pass |
| 4c | `slipfork down` | `✓ Stopped hello`; parent `/api/db` now `Misdirected Request`; fork still answers | pass |
| 4d | `slipfork drop try-it` (as first written) | `error: fork try-it has uncommitted changes` / `next: slipfork drop try-it -f`; exit 1 | FAIL in docs -> fixed: `drop try-it -f` |
| 4d' | `slipfork drop try-it -f` (docs fixed) | `✓ Dropped try-it (494ms)`; `.forks/` empty; fork host answers `Misdirected Request` | pass |
| 5a | `Dockerfile` (base/dev/prod), `.dockerignore`, `Forkfile` with `on dev` as written; `slipfork features` | `FEATURE STATE IMPLIES` / `●  dev  active` (matches docs) | pass |
| 5b | `slipfork features -dev` | `○  dev  inactive`, `edits: -dev`, `next: run slipfork up` (matches docs) | pass |
| 5c | `slipfork features reset` | `●  dev  active`, `next: run slipfork up` (matches docs) | pass |
| 5d | `slipfork up -F -dev` (prod stage, as first written) | `uv sync --no-dev --frozen` failed at 8/10: `Expected a Python module at: src/hello/__init__.py` | FAIL in docs -> fixed: `--no-install-project` |
| 5d' | `slipfork up -F -dev` (docs fixed) | prod image built, cmd `uv run --no-sync uvicorn app:api --host 0.0.0.0`; `✓ Ready`; `curl /api/db` OK; no front | pass, but see defect 3 |
| 5e | plain `slipfork up` after `features reset` (the docs' "next plain up boots dev") | `front ready` on 5173, `web --reload`; `curl /` 200; `/api/db` OK | pass |

Docs fixes in `docs/tutorial.md`:

- Step 4: `slipfork drop try-it` -> `slipfork drop try-it -f`, with the reason (the tutorial never commits, so every file is uncommitted and `drop` refuses without `-f`).
- Step 5: prod `RUN uv sync --no-dev --frozen` -> `RUN uv sync --no-dev --frozen --no-install-project` (the `uv init` `src/` project is not copied yet at that layer); the bullet explains the flag.

CLI defects (reported, not patched):

1. `slipfork up` silently adopts a stale root-world row with the same name. Shared ledger, first `up` in `/home/slipfork/m3226-tutorial/hello`: `adopted world hello: /var/tmp/m3225-k7q2/mnt/run2/hello -> /home/slipfork/m3226-tutorial/hello (world data stays in /var/tmp/m3225-k7q2/mnt/.slipfork-store)` then `error: cannot prepare the image store: /var/tmp/m3225-k7q2/mnt/.slipfork-store is not on Btrfs`. The adopted row keeps the non-Btrfs store.
2. No verb removes that stale row. `slipfork down hello` prints `✓ Stopped hello` and the row stays `stopped`; `slipfork drop hello` prints `error: hello is a root world; drop only removes forks` / `next: slipfork down hello`. CLI gap: a root world cannot be forgotten.
3. `slipfork up -F -dev` writes `"-dev"` into `.slipfork/features.json`. Verified: `features reset` -> `"edits": []`; after `up -F -dev` -> `"edits": ["-dev"]`. The docs say `-F` leaves that file untouched.
4. Judgment, not changed: `drop` treats boot-created untracked files (`.slipfork/`, `.pnpm-store/`, and the tutorial's files) as uncommitted changes. The docs now say so; the CLI behavior is unchanged.

Droplet state left behind: `/home/slipfork/m3226-ws` (3.0 GiB private store, the tutorial checkout, `env.sh`, driver scripts),
an empty `/home/slipfork/m3226-tutorial`, and `/dev/shm/m3226-runtime`. The `rm -rf` allowance covers only `/var/tmp/*`, and
`do_vm.py` has no path cleanup, so these were not removed. The bind mount is unmounted and the shared `slipfork` user unit is started again.
The shared ledger still carries the adopted `hello` row (now pointing at `/home/slipfork/m3226-tutorial/hello`, store `/var/tmp/m3225-k7q2/mnt/.slipfork-store`).

`make docs-check`: green (`zensical build --strict`: No issues found; forkfile highlighting ok; `check_docs_honesty` OK).

## 2026-12-02T20:58 [doc-writer]

status active -> done
