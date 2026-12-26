# 01 — The `Forkfile` Specification

Slipfork runs your cloud environment locally in a box; CI is the clutch. One `Forkfile` at your repository root declares backing resources, runtime `env` and secrets, and the `image`s that enclose the `service`s running inside them.

```forkfile
# forkfile: 0.1

features {
  dev = [mail]
  mail
}

domain main
postgres pg { database app_db }
valkey cache
s3 uploads
s3 assets {
  policy public-read
  cdn edge
}

env common {
  DATABASE_URL   = app_db.url
  VALKEY_URL     = cache.url
  UPLOADS_URL    = uploads.url
  ASSETS_CDN_URL = edge.url
  PUBLIC_URL     = self.url
  LOGIN_URL      = "${self.url}/login"
  COOKIE_DOMAIN  = main.name
  SECRET_KEY     = secret(SECRET_KEY, random_string(50))
}

image api . {
  on dev: stage dev
  use env common

  service web {
    port 8000
    route /api
    on dev: run: @uv run uvicorn app.main:app --reload --host 0.0.0.0 --port $port
  }
}
```

## 1. Version header and identifiers

Line 1 is `# forkfile: 0.1` while Slipfork is pre-`1.0`; any other value fails before a container starts, with a `Forkfile:<line>:<col>` caret span. Hyphenated ids (`app-db`, `edge`) are valid everywhere, including property access, and every declaration shares one flat, globally unique namespace. `self` is reserved and can never be declared: it always means the app's own `self.url` (scheme + host), `self.domain` (bare hostname), and `self.scheme`.

```mermaid
flowchart LR
  Decl["Hostname id\ndomain | cdn | s3 | route domain <id>"] --> Check{"RFC 1123 label?\n[a-z0-9-], alnum edges\n1..=63 (s3: 3..=63, non-IPv4)"}
  Check -->|"yes"| Ok["Valid .localhost / S3 authority"]
  Check -->|"no"| Err["Static Forkfile:line:col error\n+ next: suggested slug"]
```

`domain`, `cdn`, `s3` and `route ... domain <id>` labels are lowercase `[a-z0-9-]` with alphanumeric edges; buckets are `3..=63` and never IPv4-shaped.

## 2. `image <id>` and build-time `arg`

Each `image` declares a rootfs and encloses the `service`s and hooks that run inside it, built and cached natively on Btrfs + `crun` with zero Docker dependency.

| Form | Meaning |
| :--- | :--- |
| `image api . { ... }` | Build `<dir>/Dockerfile` natively |
| `image api { ... }` | Build `./api`, the folder named after the id; that folder is the default `workdir`; a missing folder is refused statically, before any pod starts |
| `image api ./backend { ... }` | Build in `./backend`; that directory is the default `workdir` |
| `image mailpit from axllent/mailpit:latest { ... }` | Pull OCI layers over HTTPS |
| `arg KEY = <expr>` | Build-time value; `secret(...)` is rejected statically |
| `service web { port 3000 }` | Exposes `web.port` and `web.name` to `arg`; `env` also reads them (see §5) |

With no folder, `image <id> { ... }` builds `./<id>`, the folder named after the id relative to the Forkfile's directory, with no fallback or search. An id never contains `/` or `..`, so `./<id>` is always a direct child of the Forkfile's directory.

A missing `./<id>`, or a file at that path, is refused statically, before any pod starts, on the `<id>` token with `Forkfile:<line>:<col>` and one `next:` line: `next: create ./<id>, or name the folder: image <id> <dir> {`. `slipfork fmt` keeps the implicit form.

The folder test runs wherever the project directory is known, so every command that opens a project refuses a missing folder; `slipfork fmt` and `slipfork features` only read the file and never refuse a missing folder. A folder without a `Dockerfile` is not refused here; it fails at build exactly as `image api .` does.

`arg` expressions read the same flat symbol namespace as `env`, so a service's running port flows straight into the `Dockerfile`:

```forkfile
postgres pg { database app_db }
valkey cache
s3 assets { policy public-read }

image api . {
  arg ASSETS_URL = assets.url
  arg VALKEY_PORT = cache.port
  arg PORT = web.port
  on dev { arg DEBUG = "1" }

  service web {
    port 3000
    route /
    run: app --port $port
  }
}
```

A service's `port` must be declared unconditionally in its body; a `port` inside `on dev` never satisfies `web.port`, `web.private_host` or `web.private_url`. An arg whose expression does not evaluate fails at `Forkfile:line:col`, naming the arg and the valid properties; no build arg is ever silently dropped.

`web.private_host` and `web.private_url` are runtime values, so an `arg` that names either one fails statically at `Forkfile:line:col` with `next: use 'env' for runtime service addresses; 'arg' takes build-time values such as web.port`.

`workdir`, `dockerfile` and `stage` override inside the block. Build-time `arg`s are never runtime `env`, and a secret-tainted `arg` in any `on` branch fails the file.

## 3. `features` and `on <expr>`

`dev` is built in and active for every local command: it is the switch that bind-mounts the checkout at `/project`. `-F -dev` (or `--no-default-features`) drops it and runs each image's own `ENTRYPOINT`/`CMD` with no `/project` bind.

With `dev`, a Dockerfile-built image overlays its live build context at the target stage's effective `WORKDIR` and at any distinct whole-context `COPY`/`ADD` destination, so `slipfork exec` and `slipfork shell <target>` see host edits immediately. A root-context image (`image notes .`) keeps its checkout bind (the `/project` bind of the checkout) under a `WORKDIR` at `/project`.

The overlay always uses the resolved context: a subfolder context (`image api ./api`, or the implicit `image api`, which resolves to `./api`) is overlaid at its `WORKDIR` even when that is `/project`, so `/project` shows `api/`'s files. Only a `WORKDIR` already at `/project/api`, or beneath it, needs no overlay, and an overlay at `/project` hides the checkout bind there.

A stage that never sets `WORKDIR` still runs from `/`, which cannot be overlaid, so a `dev` boot refuses before any pod starts (one line + `next:`). A build context outside the checkout refuses the same way.

`-F -dev` keeps the image copy and its `WORKDIR`.

`features` declares extra switches and groups. The default base is `{dev} ∪ features.default`, and a group implies its members transitively, so `dev = [mail]` turns `mail` on whenever `dev` is on. `-F/--features` edits that set per command (`-F mail`, `-F +mail`, `-F -dev`, `-F dev,mail`), and `slipfork features` persists the same edits to `.slipfork/features.json`.

`on <expr>` accepts `dev`, `!dev`, `dev & mail` and `staging | preview`, switching Dockerfile stages, conditional `arg`s, hot-reloading `run:` commands and dev-only services. Slipfork type-checks every branch before booting anything.

`else` closes a guard instead of mirroring it: `on dev { … } else { … }` for blocks, `on dev: … else: …` for one-line items, and `else on <expr>` to chain a second condition. The plain `else` runs only when neither the `on` condition nor any earlier `else on` matched. Write one `on dev { … } else { … }` rather than mirroring the condition with its negation.

An inline `on <expr>: <item>` may be followed by `else` on the next line, including `else { … }`, `else: <item>`, and `else on <expr> …`. `slipfork fmt` canonicalizes any inline `on` that carries an `else` to the block form `on <expr> { <item> } else …`, so a reparse can never read `else` as a sibling declaration.

## 4. Resources, S3 hosts and `cdn`

The cache resource is Valkey: `valkey <id>` runs `valkey-server` from the pinned `valkey/valkey` image. The URL scheme stays `redis://`, the RESP wire protocol every Redis and Valkey client speaks.

| Declaration | Local behaviour | Typed properties |
| :--- | :--- | :--- |
| `postgres <id> { database <db> }` | PostgreSQL `18` (`version` optional) | `<db>.url` (secret), `.host`, `.port`, `.name`, `.user`, `.password` (secret) |
| `valkey <id>` | Valkey `9` (`version` optional) | `<id>.url`, `.host`, `.port` |
| `s3 <bucket>` | Private: anonymous `GET`/`HEAD` answer `403` | `<bucket>.url` (secret), `.endpoint`, `.bucket`, `.access_key`, `.secret_key` (secret) |
| `s3 <bucket> { policy public-read }` | Anonymous `GET`/`HEAD` answer `200`; writes need SigV4 | Bucket properties on `<bucket>` |
| `s3 <bucket> { policy public-read; cdn <id> }` | Bucket host plus a cloud CDN binding | bucket properties plus the CDN's `.domain` and `.url` |
| `domain <id>` | Primary `<world>.localhost` when declared first, else extra `<id>.<world>.localhost` | `<id>.name` (bare hostname; no scheme) |

Every `s3 <bucket>` always serves at `http://<bucket>.<world>.localhost`; a fork serves it at `http://<bucket>.<fork>--<world>.localhost`. No extra hostname is invented for an S3 bucket.

`cdn <id>` inside an `s3` block is a **cloud** binding only. Locally, `cdn <id>`'s `.domain` and `.url` resolve to the bucket's own `<bucket>.<world>.localhost` and `http://<bucket>.<world>.localhost`; adding a CDN never adds a separate local `<id>.<world>.localhost` hostname.

The first declared `domain` is the primary `<world>.localhost`; every later one adds `<id>.<world>.localhost`. A `domain` is a bare hostname: `<id>.name` is its only property. A URL always carries a scheme, so use `self.url` for the app's primary URL, or `"${self.scheme}://${dom_b.name}"` for another declared domain. Any URL property on a `domain` is rejected statically.

!!! warning "`cdn <id>` requires explicit `policy public-read`"

    `s3 <bucket>` defaults to private, and Slipfork never silently makes a private bucket public. Declaring `cdn <id>` without `policy public-read` fails statically:

```text
error: 'cdn edge' inside 's3 assets' requires 'policy public-read'
  --> Forkfile:18:13
   |
18 | s3 assets { cdn edge }
   |             ^^^^^^^^
next: add 'policy public-read' inside 's3 assets' to enable 'cdn edge'
```

## 5. Runtime `env` and secrets

`env` (`env <group>`, `use env <group>`, inline `env { ... }`) is strictly runtime: it reaches services and hooks on an in-memory `tmpfs`, never a `Dockerfile` build.

`var(KEY)` reads non-secret config; `var(KEY, <generator>)` generates a non-secret value the first time the key is unset. `secret(KEY)` resolves the live cloud secret over `OSPP v1` when paired and persists a local fallback otherwise; `secret(KEY, <generator>)` names the generator used while offline. The generators are `random_string(n)` (alphanumeric), `random_hex(n)`, `random_base64(n)` and `random_uuid()`.

A generator is **only** valid as the second argument of `secret`/`var`: token, length and encoding are a secret-material concern, not a config default. `??` takes a deterministic expression, so write `secret(SECRET_KEY, random_string(50))` — never `secret(SECRET_KEY) ?? random_string(50)`, which fails statically. Use `??` for deterministic config such as `var(THIRD_PARTY_API_URL) ?? "https://thirdparty.com"`.

A double-quoted string interpolates with `"${<expr>}"`, so URLs compose without concatenation: `LOGIN_URL = "${self.url}/login"` or `"${self.scheme}://${dom_b.name}/api"`. Secret-tainted values print as `[REDACTED]` and zeroize on drop.

### Service properties

A service's loopback address reaches `env` as `web.private_host`, `web.port` and `web.private_url`, where `web` is the service id. `web.private_host` is `127.0.0.1` and `web.private_url` is `http://127.0.0.1:<port>`, so a sibling service calls it without a hard-coded port.

`self.url` stays the public `<world>.localhost` URL, and `web.private_url` never leaves the world.

| Property | Value | In `env` | In `arg` |
| :--- | :--- | :---: | :---: |
| `web.private_host` | `127.0.0.1` | yes | no (runtime) |
| `web.port` | the declared `port` | yes | yes |
| `web.private_url` | `http://127.0.0.1:<port>` | yes | no (runtime) |
| `web.name` | unchanged | yes | yes |

All three address properties need the service's unconditional `port`. A missing or conditional `port` fails at `Forkfile:line:col` with `next: declare 'port' unconditionally in service 'web'`. An unknown property such as `web.foo` fails at the same location and lists the valid ones: `web.private_host`, `web.port`, `web.private_url`, `web.name`.

The retired `<service>.url` and `<service>.host` are removed with no alias. Each fails at `Forkfile:line:col`, and its `next:` names `<service>.private_url` or `<service>.private_host`. `<service>.port` is unchanged.

A fork resolves its own world's copy of the service, so the value always points inside that world.

A service declared only under an `on` branch that is off is not running. An `env` value that reads it (`worker.private_url`, `worker.private_host`, `worker.port` or `worker.name`) fails at `Forkfile:line:col` with `next: declare 'worker' for the active features, or drop the value`, and the boot refuses.

`-F +feature` re-evaluates the branch, so a read of a service declared under it resolves once that branch is on. `name` is refused too, because a service that is not running is not in the world the read would name.

No readiness wait is added: `web.private_url` is a literal, so the boot DAG is unchanged. A consumer that calls the API at request time must tolerate an API that is not up yet.

`run:` and hook commands gain no new token, and §7 is unchanged. A `$<id>.<prop>` read where `<id>` is a declared symbol, such as `$web.private_url` or `$backend.url` for an `image`, fails at `Forkfile:line:col` on the `$`: the shell would expand `$<id>` to empty.

For a symbol with properties, the `next:` line names the `env` entry to write instead, such as `env { WEB_PRIVATE_URL = web.private_url }` and then `$WEB_PRIVATE_URL`; an `image` has no properties, so `next:` says to drop the property. Names that declare no symbol, such as `$HOME.bak`, stay shell text.

A command reads the value through the env var that the `env` entry defines, e.g. `$API_URL`.

```forkfile
# forkfile: 0.1

image api . {
  service web {
    port 8000
    route /api
    run: @uv run uvicorn app.main:app --host 0.0.0.0 --port $port
  }
}

image frontend ./frontend {
  env {
    API_URL = web.private_url
  }

  service front {
    port 3000
    route /
    run: node server.js
  }
}
```

Server-side code in `front` reads `API_URL` from its environment and calls the API inside the world. Browsers keep using the public `self.url` and the `/api` route.

## 6. Ports, routes and domains

Each HTTP `service` declares one public `port <u16>`, available as `$port` and injected as `PORT`, plus optional `internal_ports [8081, ...]`. Routes preserve the matched prefix by default.

| Route | Path match | Authority |
| :--- | :--- | :--- |
| `route /api` | `/api/users` -> `/api/users` | primary `<world>.localhost` |
| `route /api strip-prefix` | `/api/users` -> `/users` | same |
| `route /api rewrite /v1` | `/api/users` -> `/v1/users` | same |
| `route exact /healthz` | `/healthz` only | same |
| `route / domain admin` | `/` | `admin.<world>.localhost` |
| `route / domain mail` | `/` | `mail.<world>.localhost` |

The first declared `domain` **is** the primary world domain: `main.name` above evaluates to `<world>.localhost`, so an unfiltered route and `route / domain main` both answer on `http://<world>.localhost`. Later declared domains only add subdomains.

`strip-prefix` and `rewrite <path>` are mutually exclusive, and a route naming an undeclared `domain` fails statically. A service that wants its own host declares `domain <id>` inline or inside `on <expr> { … }` and writes `route / domain <id>`:

```forkfile
on mail {
  domain mail
  image mailpit from axllent/mailpit:latest {
    service mailpit {
      port 8025
      route / domain mail
    }
  }
}
```

## 7. Services, hooks and `@<tool>` prequels

- **Hooks and `run`:** `service <id>` supports `before-start`, `pre-deploy`, `post-deploy`, `failed-deploy`, and `run:` / `run { ... }` (optional with an OCI `ENTRYPOINT`/`CMD`), expanding `$port` and `$env.KEY` without shell word-splitting.
- **`failed-deploy`:** runs once after a failed boot, so cleanup or a breadcrumb never hides the real error. If it fails, it writes a stderr line in its own `failed-deploy` row, with no `[i/n]` counter because it is not a plan row: `failed-deploy hook <owner> failed (exit N): <first error line>`, then `next: slipfork logs -r <id>`. That row prints above the original `✗` error, which is still printed unchanged and still decides the exit code.

  ```forkfile
  image api ./api {
    env {
      APP_NAME = "billing-api"
    }

    service api {
      port 8000
      pre-deploy: uv run --no-sync alembic upgrade head
      run: uv run --no-sync uvicorn app.main:app --host 0.0.0.0 --port $port
      failed-deploy: echo "deploy failed for $env.APP_NAME"
    }
  }
  ```

  - **Which hooks run:** when the failing step belongs to an image (its hooks, `@<tool>` prequels or services), every `failed-deploy` declared inside that image runs, image-level and service-level, in declaration order. A failing resource belongs to no image, so every declared `failed-deploy` runs.
  - **When it never runs:** on success, on an invalid Forkfile, or when an image fails to build, because those stop before the deploy starts. A failure that is not a step failure, such as a graph cycle or a stamp write error, runs none.
  - **Where it runs:** after in-flight steps settle and before `up` reports the failure, in the same rootfs, workdir and `$env.KEY`/`$port` expansion as the other hooks. Its output streams live as its own `failed-deploy` row.
  - **Not part of the stamp:** editing a `failed-deploy` never moves the world epoch, so `before-start when changed(...)` and `pre-deploy` stamps and the paired warm fork stay valid. Like any `Forkfile` edit it does change the spec digest, so a running world reconciles on the next `up`. It never runs on a successful boot, so nothing it does is recorded.
- **`on <expr>` inside command blocks:**

  ```forkfile
  service front {
    before-start when changed(package.json, pnpm-lock.yaml) {
      on dev {
        pnpm install
      } else: pnpm install --frozen-lockfile
    }
    run {
      on dev {
        @pnpm exec vite dev --host 0.0.0.0 --port $port
      } else {
        pnpm install
        node build
      }
    }
  }
  ```

  `on <expr>: <cmd>` and `on <expr> { ... }` guard individual lines inside every hook block, nesting to any depth; `else: <cmd>`, `else { ... }` and `else on <expr>` close the guard, on the same or the next line. Each guarded condition is type-checked statically and inactive branches never run, while `on` stays a literal command word unless a complete condition is followed by `:` or `{`.
- **`before-start when changed(...)`:** hashes inputs against `.slipfork/` stamps, so an unchanged step skips in under 1 ms and the stamps travel into every fork.
- **`@<tool>` auto-prequels:** `@uv`, `@poetry`, `@pnpm`, `@npm`, `@yarn`, `@bun`, `@composer`, `@bundle`, `@go` and `@cargo` synthesize one deduplicated `(image, lockfile_dir)` install node.
- **`@uv` writes the world's env, never the checkout:** the prequel syncs into `envs/<world>/<image>`, bound at `/opt/slipfork/venv`, and pods pin `UV_PYTHON_DOWNLOADS=never` and `UV_PYTHON_PREFERENCE=only-system`, so they run the image's own Python. A `requires-python` the image cannot satisfy fails setup with one cause line plus `next:`.
- **`@pnpm` / `@npm` / `@yarn` / `@bun` write the world's `node_modules`, never the checkout's:** in a `dev` world each install syncs into `envs/<world>/<image>.node[.<lockdir>]`, overmounted at the in-pod path of `<lockdir>/node_modules` in every pod of that image. A pod's `pnpm install` never replaces the host's tree, and no pod reads a host `node_modules`.
  - A host `pnpm install` is fine and is never read by a pod.
  - The overmount covers every path the context shows: the overlaid `WORKDIR`, each whole-context `COPY`/`ADD` destination, and `/project`. A nested whole-context destination, such as `COPY . /app/src` under `WORKDIR /app`, resolves to the context root, and a pod path resolves through the longest overlay that holds it.
  - The next `up` re-installs in the pods when `pnpm-lock.yaml`, `package.json`, `pnpm-workspace.yaml` (for example `allowBuilds`) or `.npmrc` changes, or when the env's install marker is missing. Pods pin their package-manager caches to the store-level `<store>/cache/node`, never their own `$HOME`.
  - A non-`dev` world binds no checkout, so it gets no overmount.
  - **`@bun` lockfile.** A bun install reads `bun.lock` (the preferred name) or `bun.lockb`, bun's binary lockfile, from the image folder or the nearest folder above it. A first `up` with neither installs and writes `bun.lock` into the image folder, as `@pnpm`, `@npm` and `@yarn` do, and the next `up` re-installs when that file changes.
  - **JS workspaces.** A lockfile directory that declares a workspace (`pnpm-workspace.yaml` with `packages:`, or a `package.json` `workspaces` array or `{packages: [...]}`) gets one env per package, `envs/<world>/<image>.node.<escaped package dir>`, overmounted at `<package>/node_modules` beside the root's. No pod reads or writes a host `node_modules` of the workspace. All four managers take a workspace the same way: `@pnpm` reads `pnpm-workspace.yaml`, and `@npm`, `@yarn` and `@bun` read `package.json` `workspaces`.
    - Globs (`*`, `?`, `**`) are relative to the lockfile directory and match only directories that hold a `package.json`. `**` never descends into `node_modules` or dot-directories. `!` entries exclude packages; a list with only exclusions is refused.
    - `up` fails closed before any pod starts, with one line and a `next:` remedy, when:
      - a pattern matches no package directory, or every package is excluded;
      - a package lies outside the lockfile directory, from an absolute or `..` pattern;
      - a package directory is a symlink;
      - a manifest the workspace reads is a symlink or cannot be read: the root's `pnpm-workspace.yaml` or `package.json`, or a package's `package.json`;
      - a package declares a workspace of its own (a nested workspace);
      - a pattern uses glob syntax outside `*`, `?` and whole `**` segments: `{ } [ ] ( )`, a backslash, or `!` anywhere but the first character.
- **`@<tool>` means "sync at boot":** the prequel marker belongs inside `on dev`, because it always synthesizes that deduplicated `uv sync` / `pnpm install` node — including dev dependencies. A hook treats `@<tool>` only as that boot-time prequel marker; the hook runner never rewrites it to a direct binary.
- **Slipfork never rewrites `uv`:** `uv run` executes verbatim, so it syncs per `uv`'s own rules. A non-`dev` world should write `uv run --no-sync …` explicitly in `run:` and in `before-start`/`pre-deploy`/`post-deploy`/`failed-deploy`; `slipfork exec` is passed through untouched too.

## 8. Validation and tooling

Slipfork type-checks every `on` combination before booting anything, with `Forkfile:line:col` carets and one `next:` remedy. It ships comment-preserving `slipfork fmt` (`--check`), a standalone cross-platform `slipfork-lsp` stdio server, and a Zed extension.
