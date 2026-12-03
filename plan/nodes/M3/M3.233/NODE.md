---
id: M3.233
title: "@uv: pod venv lives in a world-owned env subvolume, never the host's .venv"
kind: task
status: done
owner: implementer
priority: 3
depends_on: []
paths:
  - "crates/slipfork/src/world/**"
  - "crates/slipfork/src/boot/**"
  - "crates/slipfork-world/src/**"
  - "crates/slipfork-forkfile/src/**"
  - "crates/slipfork/tests/**"
  - "crates/slipfork-world/tests/**"
  - "specs/01-forkfile.md"
  - "specs/03-under-the-hood.md"
  - "docs/**"
  - .github/workflows/ci.yml
attempts: 0
max_attempts: 3
escalation: none
created: "2026-12-03T01:19"
updated: "2026-12-03T09:14"
---

# Owner repro (getting-started path, real host)

`uv init test2 && uv add granian` on the host, a `Dockerfile` `FROM python:3.14-slim AS dev`
(`RUN pip install uv`, `WORKDIR /project`), `run: @uv run granian --reload --interface wsgi app:app`
on `dev`, then `slipfork up`. Later the owner runs `uv add 'granian[reload]'` on the host, and the
next `up` skipped setup (stamp trusted) and failed with `executable file /project/.venv/bin/granian
not found`. Root causes:

1. The setup pod's `uv sync` and the host share one `.venv` through the `/project` bind mount. A
   pod-side `uv` rewrites the host's interpreter link, and a host `uv` rewrites what pods exec.
2. A pod's `uv` downloads a managed CPython into `$HOME`, which the service pod does not have, so
   the venv's shebang interpreter is missing.
3. The setup stamp is trusted over what is on disk, so a deleted or stale env is never re-synced.
4. A missing shebang interpreter is reported as "missing dynamic library?" instead of by name.

# Design (conductor decision; implement this)

1. **World-owned env subvolume, outside the checkout.** Per world, per image, one Btrfs
   subvolume `<world>/envs/<image>` owned by the world engine (`slipfork-world`). Every pod of that
   image (setup, hooks, services, `exec`) binds it read-write at the fixed in-pod path
   `/opt/slipfork/venv`. `UV_PROJECT_ENVIRONMENT=/opt/slipfork/venv` is pinned there. Pods never
   read or write the checkout's `.venv`. Forks snapshot `envs/*` with the world (CoW, inside the
   existing `snapshot_ms` budget); a fork's env is independent after publication.
2. **Image Python only.** Pods pin `UV_PYTHON_DOWNLOADS=never` and `UV_PYTHON_PREFERENCE=only-system`
   (owner module: `slipfork-forkfile` `PrequelTool` row for `uv`, carried as `pod_env`; world-owned,
   a `Forkfile` `env` entry cannot override it). A `requires-python` the image cannot satisfy fails
   the setup step with one line + `next:` (`uv`'s own `error:` line, classified by
   `uv_interpreter_mismatch`).
3. **Setup is verified against reality before any skip.** The setup key covers image head,
   `uv.lock` and `pyproject.toml`. A stamp match still re-runs setup when the env subvolume is
   missing or empty, its `bin/python` link is broken inside the image, or the interpreter is not
   executable. No stamp overrides disk.
4. **Direct-bin launch** resolves `@uv run <bin>` to `/opt/slipfork/venv/bin/<bin>`, never
   `<workdir>/.venv/bin/<bin>`. A `VIRTUAL_ENV=/opt/slipfork/venv` and `PATH` prefix match.
5. **Missing shebang interpreter is named.** When a direct-bin shim's shebang interpreter does not
   resolve inside the image, refuse the launch with `` `<bin>` runs `<interpreter>`, which the image
   does not provide `` and a `next:` naming one image that ships it. Never "missing dynamic library?".
6. **Specs and docs.** `specs/03-under-the-hood.md` (§1 layout: drop `.venv` from the project
   subvolume, add `envs/`; §3 lines ~89–90 and ~196 direct-bin + umask text); `specs/01-forkfile.md`
   §7 prequels (`@uv` writes the env, never the checkout). `docs/tutorial.md` and `docs/index.md`:
   `FROM python:3.14-slim`, remove the "Pin Python 3.13" warning and the `--python 3.13` workaround.
   Teach: a host `uv add` is fine, the next `up` re-syncs the pods from the lockfile. Update
   `docs/under-the-hood.md` and `docs/agents-and-opencode.md` where they say a fork inherits `.venv`.
7. **Audit, do not fix.** `@pnpm`/`@npm`/`@yarn`/`@bun` have the same host/pod `node_modules`
   clash. File ONE follow-up node with the analysis and the same-pattern design (no fix here).

# Current working tree (from the first attempt, reuse what fits)

Uncommitted on `release/0.2.0` in `slipfork-forkfile` (`boot.rs`, `lib.rs`, `boot/tests.rs`):
`PrequelTool.pod_env`, `UV_POD_ENV`, `uv_interpreter_mismatch` (+ unit test). In
`slipfork/src/world/runtime/`: `helpers.rs` (`ServiceLaunch::resolve` now returns `Result`;
`missing_shebang_interpreter`), `helpers/tests.rs` (`image_rootfs`, `resolve_launch`, shebang test),
`steps.rs` (`UV_INTERPRETER_REMEDY`, mismatch remedy in `run_once`), `pods.rs` (`pod_env_for` pins
`UV_POD_ENV`), `runtime.rs` (`uv_world`), `rootfs.rs` (test call sites). The `.slipfork/venv` path
in those files is the OLD design and must change to `/opt/slipfork/venv` with the env subvolume.
Unit tests pass (`cargo test -p slipfork --bins -- runtime::`, 17 green; `slipfork-forkfile` green).

# Slices (commit each as `[M3.233] ...`, explicit paths)

- **S1 env subvolume + uv wiring:** world engine creates/forks/keeps `envs/<image>`; pods bind it at
  `/opt/slipfork/venv`; pins; reality-checked setup; direct-bin path; interpreter-mismatch remedy.
- **S2 shebang naming + specs/docs:** missing-interpreter refusal, specs 01/03, docs tutorial/index.

# Acceptance (live on the droplet, `tools/do_vm.py sync` then the owner flow)

- Host checkout: `uv init` + `uv add granian`, `FROM python:3.14-slim` → `up` Ready; `curl` returns
  `hello from get-started`.
- Host `uv add 'granian[reload]'` then `up`: the host `.venv` interpreter link and inode are the same
  before and after every `up`; pods re-sync from the lockfile.
- `--reload` picks up an edit to `app.py` without restart.
- `rm -rf .venv` on the host changes nothing for pods.
- Deleting `<world>/envs/<image>` makes the next `up` re-sync it.
- `python:3.13-slim` with `requires-python >=3.14`: setup fails with one line + `next:`, the host
  `.venv` untouched.
- Lab tests per slice; `make check`; Triad once (one fix pass, then follow-ups); no push.
