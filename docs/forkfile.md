# The Forkfile

`Forkfile` at the repository root is the whole topology: images, resources, runtime `env`, services
and routes. One file expresses local development and production, so your machine and CI agree.

```forkfile
# forkfile: 0.1

features {
    dev = [mail]
    mail
}

domain main
postgres pg {
    database app_db
}
valkey cache
s3 uploads
s3 assets {
    policy public-read
    cdn edge
}

env common {
    DATABASE_URL = app_db.url
    VALKEY_URL = cache.url
    UPLOADS_URL = uploads.url
    ASSETS_CDN_URL = edge.url
    PUBLIC_URL = self.url
    LOGIN_URL = "${self.url}/login"
    COOKIE_DOMAIN = main.name
    SECRET_KEY = secret(SECRET_KEY, random_string(50))
}

image api . {
    on dev: stage dev
    use env common

    service web {
        port 8000
        route /api
        pre-deploy: uv run --no-sync alembic upgrade head
        on dev: run: @uv run uvicorn app.main:app --reload --host 0.0.0.0 --port $port
    }
}
```

`slipfork fmt` rewrites a Forkfile in canonical form. `slipfork fmt --check` exits non-zero when a file is not formatted, so CI can gate on it.

## The version header

While Slipfork is pre-`1.0`, line 1 is `# forkfile: 0.1`. Any other value fails before a container
starts, with a `Forkfile:<line>:<col>` caret span naming the token.

## `features` and `on`

`dev` is built in and active for `up`, `fork` and `env`; it is what bind-mounts your checkout at
`/project`. Declare only extra switches, and let groups imply their members: `dev = [mail]` turns
`mail` on whenever `dev` is on. Drop `dev` per command with `-F -dev` or `--no-default-features`.

With `dev`, the image's live build context is mounted at the stage's `WORKDIR`, so `slipfork exec` and
`slipfork shell <target>` see your edits immediately. A root-context image keeps the checkout bind under a `/project` `WORKDIR`; a subfolder context (`image api ./api`) is mounted at its `WORKDIR` even when that is `/project`.

The mount shows your checkout's **host** ownership and modes. A service with a strict writability
check refuses a group-writable tree, so run this in the checkout when that happens:

```console
$ chmod -R g-w,o-w .
```

A stage with no `WORKDIR` (still `/`) refuses a `dev` boot with one line + a `next:` hint.
`-F -dev` keeps the image copy instead.

`slipfork features` shows the resolved set and persists edits (`slipfork features +mail`,
`slipfork features -dev`, `slipfork features reset`) into `.slipfork/features.json` for the next boot.

`on <expr>` accepts `dev`, `!dev`, `dev & mail`, and `staging | preview`. It can select a Dockerfile
`stage`, add a conditional `arg`, swap in a hot-reloading `@`-prefixed `run:`, or add a dev-only tool
like `mailpit`. `else` closes a guard instead of mirroring it: `on dev { … } else { … }`,
`on dev: … else: …`, and `else on <expr>` chains. Slipfork type-checks every `on` branch at once
before booting anything.

In the production shape (`-F -dev`) a service needs no `else` at all: omit `run:` and Slipfork runs
the image's own `ENTRYPOINT`/`CMD`, so the Dockerfile stays the single source of truth.

This excerpt is not a complete file: it has no `# forkfile: 0.1` header, so it is shown as plain text. Add it beside an `image` block.

```text
image frontend ./front {
  on dev: stage dev
  service front {
    port 3000
    route /
    on dev {
      port 5173
      run: @pnpm exec vite dev --host 0.0.0.0 --port $port
    }
  }
}
```

## `image` scopes

| Form | Meaning |
| :--- | :--- |
| `image api . { ... }` | Build `./Dockerfile` natively on Btrfs |
| `image api { ... }` | Build `./api`, the folder named after the id; that folder is the default `workdir` |
| `image frontend ./front { ... }` | Build in `./front`; `front` is the default `workdir` |
| `image mailpit from axllent/mailpit:latest { ... }` | Pull an OCI image over HTTPS |
| `dockerfile <path>` / `stage <name>` / `workdir <path>` | Overrides inside the block |
| `arg KEY = <expr>` | Build-time only; `secret(...)` is rejected statically |
| `service web { port 3000 }` | Exposes `web.port` and `web.name` to `arg`; `env` also reads `web.private_host` and `web.private_url` (see *Service addresses*) |

`image api { ... }` builds `./api` with no fallback search. A missing `./api`, or a file at that path, is refused before any pod starts with `next: create ./api, or name the folder: image api <dir> {`.

This excerpt is also plain text: `app` in `run:` is a placeholder for your own binary.

```text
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

Declare `port` unconditionally in the service body; an active `on dev { port 5173 }` may still
override the running port at boot. An `arg` whose expression does not evaluate is a
`Forkfile:line:col` error that names the `arg`; it is never silently dropped.

Every `service` and hook inside the block inherits the rootfs, the default `workdir`, `use env`
groups and the bind-mounted project subvolume.

!!! warning "`arg` is never secret"

    Build-time `arg` values bake into image layers. Slipfork rejects `secret(...)` and any
    secret-tainted property there; runtime `env` is the only place a secret belongs.

## Resources

Top-level resources and named child resources share one flat, globally unique symbol namespace.

| Declaration | Local behaviour | Typed properties |
| :--- | :--- | :--- |
| `postgres pg { database app_db }` | PostgreSQL 18 (`version` optional) | `app_db.url`, `.host`, `.port`, `.name`, `.user`, `.password` |
| `valkey cache` | Valkey 9 (`version` optional) | `cache.url`, `.host`, `.port` |
| `s3 uploads` | Private: anonymous `GET` answers `403` | `uploads.url`, `.endpoint`, `.bucket`, `.access_key`, `.secret_key` |
| <code>s3 assets {<br>  policy public-read<br>  cdn edge<br>}</code> | `public-read` bucket plus a cloud CDN binding | bucket properties + the CDN's `.domain` and `.url` |
| `domain main` | Primary host only: `<world>.localhost` | `main.name` (bare hostname) |

A `valkey` resource's `.url` is a `redis://` URL: the RESP protocol every Valkey client speaks.

A plain `s3` bucket is `policy private` by default: anonymous `GET`/`HEAD` answer `403`.

Every `s3` bucket serves at `http://<bucket>.<world>.localhost`; a fork serves it at
`http://<bucket>.<fork>--<world>.localhost`. `cdn <id>` is a **cloud** binding only: locally its
`.domain` and `.url` resolve to the bucket's own URL, and no separate `<id>.localhost` hostname
exists.

!!! tip "A domain is a hostname, not a URL"

    `domain main` exposes `main.name` (`acme-shop.localhost`) and nothing else. A URL always needs a
    scheme: use `self.url` for the app's primary URL, or `"${self.scheme}://${dom_b.name}"` for
    another declared domain. Any URL property on a `domain` fails statically, with one `next:`
    remedy.

!!! warning "`cdn` never silently publicizes a bucket"

    `cdn <id>` requires an explicit `policy public-read` inside the same `s3`; otherwise the file
    fails at `Forkfile:line:col` with one `next:` remedy.

Any `domain`, `cdn`, bucket, or `route ... domain <id>` label outside RFC 1123 (`1..=63`,
lowercase `[a-z0-9-]`, alphanumeric edges; buckets `3..=63` and never IPv4-shaped) fails statically.

## Runtime `env` and secrets

`env` is strictly runtime: it reaches services and lifecycle hooks, never a `Dockerfile` build.

```forkfile
# forkfile: 0.1

domain main

env common {
    PUBLIC_URL = self.url
    LOGIN_URL = "${self.url}/login"
    COOKIE_DOMAIN = main.name
    SECRET_KEY = secret(SECRET_KEY, random_string(50))
    THIRD_PARTY_API_URL = var(THIRD_PARTY_API_URL) ?? "https://thirdparty.com"
}
```

`var(KEY)` reads non-secret config: your host environment first, then values a generator stored
earlier. `secret(KEY)` reads the local offline secret you store with `slipfork secret set COMPONENT.KEY`;
when nothing is stored, the variable stays unset. `secret(KEY, <generator>)` and `var(KEY, <generator>)`
draw one value from the generator when nothing is stored, keep it locally, and reuse it on later `up`s.
The generators are `random_string(n)`, `random_hex(n)`, `random_base64(n)`, and `random_uuid()`.

A generator is valid **only** as that second argument. `??` is a deterministic fallback, so
`secret(SECRET_KEY, random_string(50))` is right and `secret(SECRET_KEY) ?? random_string(50)` is
rejected. Double-quoted strings interpolate with `"${<expr>}"`, so compose URLs instead of
concatenating. Secret-tainted values print as `[REDACTED]`.

### Service addresses

A service's loopback address reaches `env` as three properties: `web.private_host`, `web.port` and `web.private_url`, where `web` is the service id. `web.private_url` is `http://127.0.0.1:<port>`, so a sibling service calls its API without a hard-coded port.

```forkfile
# forkfile: 0.1

image app . {
    env {
        API_URL = web.private_url
    }

    service web {
        port 8000
        route /api
        run: python3 api.py --port $port
    }

    service front {
        port 3000
        route /
        run: node server.js
    }
}
```

`front` reads `API_URL` from its environment and calls the API inside the world, while browsers keep using the public `self.url` and the `/api` route.

| Property | Value | In `env` | In `arg` |
| :--- | :--- | :---: | :---: |
| `web.private_host` | `127.0.0.1` | yes | no |
| `web.port` | the port the service runs on (an active `on` override of `port` applies) | yes | yes |
| `web.private_url` | `http://127.0.0.1:<port>` | yes | no |
| `web.name` | unchanged | yes | yes |

The service needs an unconditional `port`. Without one, the file fails at `Forkfile:line:col` with `next: declare 'port' unconditionally in service 'web'`.

An unknown property such as `web.foo` fails at the same place and lists the valid ones: `web.private_host`, `web.port`, `web.private_url` and `web.name`.

An `arg` that names `web.private_host` or `web.private_url` fails with `next: use 'env' for runtime service addresses; 'arg' takes build-time values such as web.port`.

A service declared only under an `on` branch that is off has no process, so an `env` value that reads it fails at `Forkfile:line:col` with `next: declare 'worker' for the active features, or drop the value`. Booting the world and `slipfork env` both refuse. Enabling that branch with `-F +feature` makes the read resolve.

The retired `<service>.url` and `<service>.host` are removed with no alias. Each fails at `Forkfile:line:col`, and its `next:` names `<service>.private_url` or `<service>.private_host`. `<service>.port` is unchanged.

!!! info "A fork reads its own world"

    A fork resolves its own world's copy of the service, so `web.private_url` always points inside that world. `self.url` stays the public `<world>.localhost` URL.

!!! warning "There is no readiness wait"

    `web.private_url` is a literal value, so the boot does not wait for the API to answer. A consumer that calls it must tolerate an API that is not up yet.

A `$<id>.<prop>` in a `run:` or hook command is refused at check time when `<id>` is a declared symbol, such as `$web.private_url`, because the shell would expand `$<id>` to empty. For a symbol with properties, the error names an `env` entry to write instead, such as `env { WEB_PRIVATE_URL = web.private_url }`, and a command then reads `$WEB_PRIVATE_URL`; an `image` has no properties, so the error says to drop the property.

## Services, ports and routes

A `service` declares one public `port`, exposed as `$port` and injected as `PORT`, plus optional
`internal_ports`. `route` preserves the matched prefix by default.

| Route | Path behaviour | Host filter |
| :--- | :--- | :--- |
| `route /api` | `/api/users` -> `/api/users` | primary `<world>.localhost` |
| `route /api strip-prefix` | `/api/users` -> `/users` | primary `<world>.localhost` |
| `route /api rewrite /v1` | `/api/users` -> `/v1/users` | primary `<world>.localhost` |
| `route exact /healthz` | `/healthz` only | primary `<world>.localhost` |
| `route / domain admin` | `/` | `admin.<world>.localhost` |
| `route / domain mail` | `/` | `mail.<world>.localhost` |

The first declared `domain` **is** the primary host: `<domain>.name` evaluates to
`<world>.localhost`, so an unfiltered route and `route / domain <first>` both answer on
`http://<world>.localhost`. Later declared domains only add subdomains.

`strip-prefix` and `rewrite` are mutually exclusive, and a route naming an undeclared `domain`
fails statically. A service gets its own host by declaring `domain <id>` inline or inside
`on <expr> { … }`. The `features` block declares `mail`, so `on mail` can gate the block; `domain main`
stays first so the world keeps its primary URL.

```forkfile
# forkfile: 0.1

features {
    mail
}

domain main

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

```forkfile
# forkfile: 0.1

image backend . {
    service api {
        port 8000
        internal_ports [8081]
        route exact /healthz
        pre-deploy: uv run --no-sync alembic upgrade head
        on dev {
            before-start when changed(prisma/schema.prisma): @pnpm exec prisma generate
            run: @uv run uvicorn app.main:app --reload --host 0.0.0.0 --port $port
        }
    }
}
```

`before-start when changed(...)` hashes its inputs against `.slipfork/` stamps. An unchanged step
skips, and the stamps travel into every fork.

In a `dev` world, a node install (`@pnpm`, `@npm`, `@yarn`, `@bun`) writes the world's own
`node_modules`, overmounted at the same path over the checkout's in every pod of that image. Host
`pnpm install` is fine and stays on your machine: no pod reads it.

The next `slipfork up` installs into the pods from the lockfile when `pnpm-lock.yaml`,
`package.json`, `pnpm-workspace.yaml` or `.npmrc` changes. A host `pnpm add` needs nothing else.
For `@bun`, the lockfile is `bun.lock`, or `bun.lockb` where bun writes the binary one. A project with
neither installs on its first `slipfork up`, which writes `bun.lock` into the image folder, the same as
`@pnpm`, `@npm` and `@yarn`.

An `@`-prefixed tool (`@uv`, `@poetry`, `@pnpm`, `@npm`, `@yarn`, `@bun`, `@composer`, `@bundle`,
`@go`, `@cargo`) installs its lockfile dependencies once per image before the service starts.
Keep those tool lines under `on dev`: a `dev` world may sync, while a non-`dev` command writes
`uv run --no-sync …` itself. A plain `uv run …` in a `run:`, a hook, or `slipfork exec` is also
safe: in a `dev` world it writes the world's env, never the checkout `.venv`, and a non-`dev` world
binds no checkout at all.

```mermaid
flowchart LR
  Img["image backend ."] --> Svc["service api"]
  Svc --> Port["port 8000"]
  Port --> Route["route /api"]
  Img --> Env["use env common"]
  Env --> Secret["secret(SECRET_KEY)"]
  Route --> URL["http://acme-shop.localhost/api"]
  Svc --> Hook["pre-deploy hook"]
  Hook --> Ready["✓ Ready"]
```

## Where next

* [CLI](cli.md) — the verbs that boot, inspect and fork this file.
* [Tutorial](tutorial.md) — build a world step by step, then fork it.
