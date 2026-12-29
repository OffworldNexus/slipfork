# Writing your first Slipfork world, part 6

This tutorial begins where part 5 left off. In this part we build the front for production, and serve the whole app with dev off.

The front's dev server only runs with dev on. A production front is a built server, so it needs its own stage, and it needs a build that does not depend on the running world.

## Build the front for production

### 1. Install the Node adapter

An adapter turns the SvelteKit build into a server for one platform. `adapter-auto` picks one for the host it runs on, and its own comments say it supports only some environments. Install `adapter-node`, which runs as a plain Node server:

```console
$ slipfork exec front -- pnpm add -D @sveltejs/adapter-node
```

```text
devDependencies:
+ @sveltejs/adapter-node 6.0.8

✓ Lockfile passes supply-chain policies
Done in 642ms using pnpm v12.31.0
```

### 2. Switch the adapter

In `front/vite.config.ts`, change the adapter import line. The `adapter()` call below it stays the same. In the same file, delete the comment line that starts `// adapter-auto only supports`, because it describes the adapter you just replaced. Keep the two comment lines after it, which apply to any adapter:

<!-- journey: replace `import adapter from '@sveltejs/adapter-auto';` -->
<!-- journey: delete-prefix `// adapter-auto only supports` -->
```ts title="front/vite.config.ts"
import adapter from '@sveltejs/adapter-node';
```

### 3. Make the build independent of the world

Replace the contents of `front/src/env.ts` with this file. The build runs once without the Forkfile's `API_URL`, so the schema accepts a missing value while building. At runtime the schema still requires it, and the Forkfile sets it:

<!-- journey: replace-file -->
```ts title="front/src/env.ts"
import { defineEnvVars } from '@sveltejs/kit/env';
import { building } from '$app/env';

// declares the variables the front reads at runtime; the Forkfile sets API_URL on the front
export const variables = defineEnvVars({
  API_URL: {
    description: "the API's address inside the world, set by the Forkfile",
    schema: (value) => {
      // the build runs the app once without the Forkfile, so only a running front requires it
      if (value === undefined && !building) throw new Error('API_URL is set by the Forkfile');
      return value;
    }
  }
});
```

### 4. Add the production stage

Replace the contents of `front/Dockerfile` with this file. Its `base` and `dev` stages match the API's, and `prod` installs the locked dependencies, builds the server and runs it:

<!-- journey: replace-file -->
```dockerfile title="front/Dockerfile"
# the shared base: Node with the pnpm the project pins, no project code
FROM node:22-slim AS base
RUN corepack enable

# installs libatomic.so.1 for the Node version pnpm downloads
RUN apt-get update && apt-get install -y --no-install-recommends libatomic1

# dev mounts your live checkout at /project
FROM base AS dev
WORKDIR /project

# prod is the last stage: it bakes the code in and builds the server
FROM base AS prod
WORKDIR /app
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml ./
RUN pnpm install --frozen-lockfile
COPY . .
RUN pnpm build
CMD ["node", "build"]
```

### 5. Ignore the host's front files

Create `front/.dockerignore` with these lines. Without it, the build context includes your host's `node_modules`, `.svelte-kit` and `build` folders, and `COPY . .` copies them into the image:

```text title="front/.dockerignore"
node_modules
.svelte-kit
build
```

### 6. Give the front both stages

Replace the contents of `Forkfile` with this file. The front's `API_URL` now applies to both shapes, and the front picks its stage and command with the `dev` feature. With dev off, the image's own command serves the built front:

<!-- journey: replace-file -->
```forkfile title="Forkfile"
# forkfile: 0.1

postgres pg {
    database app_db
}

env common {
    DATABASE_URL = app_db.url
}

image api {
    use env common
    # with dev on, the dev stage builds; with it off, the last stage (prod) builds
    on dev: stage dev

    service web {
        port 8000
        route /api

        # --reload restarts uvicorn when the mounted checkout changes
        on dev: run: @uv run uvicorn app:api --reload --host 0.0.0.0 --port $port
    }
}

image front {
    # the API's address inside the world, read by the server at runtime
    env {
        API_URL = web.private_url
    }
    # with dev on, the dev stage builds; with it off, the last stage (prod) builds
    on dev: stage dev

    service front {
        port 5173
        route /

        # dev runs Vite; with dev off, the image's own command serves the built front
        on dev: run: @pnpm exec vite dev --host 0.0.0.0 --port $port
    }
}
```

### 7. Boot the dev shape

Boot the world with dev on, so the new Forkfile runs as before. Only the ready rows are shown here:

```console
$ slipfork up
```

```text
✓ [1/7] image     api           cached  6ms
✓ [2/7] image     front         cached  5ms
✓ [3/7] resource  pg            ready  148ms
✓ [4/7] setup     uv sync       ready  305ms
✓ [5/7] setup     pnpm install  ready  1.6s
✓ [6/7] start     web           ready  @uv run uvicorn app:api --reload --host 0.0.0.0 --port 8000  1.1s
✓ [7/7] start     front         ready  @pnpm exec vite dev --host 0.0.0.0 --port 5173  1.0s
✓ Ready -> http://notes.localhost
```

### 8. Turn dev off

Turn dev off for the world. The edit saves to `.slipfork/features.json` and applies on the next boot:

```console
$ slipfork features -dev
```

```text
   FEATURE  STATE     IMPLIES
○  dev      inactive
edits: -dev
next: run `slipfork up` to apply these features
```

### 9. Boot the production shape

Boot again. The front builds its production image, runs `pnpm build` inside it, and starts the built server with `node build`:

```console
$ slipfork up
```

```text
✓ [1/5] image     api    cached  11ms
✓ [2/5] image     front  cached 7 · built 4  7.4s
✓ [3/5] resource  pg     ready  121ms
✓ [5/5] start     front  ready  152ms
✓ [4/5] start     web    ready  1.4s
✓ Ready -> http://notes.localhost
```

The production front image runs `pnpm install --frozen-lockfile` and `pnpm build` in its `prod` stage, then starts the built server with `node build`.

### 10. Check the front

Ask the root. The front answers it now, with dev off:

```console
$ curl -s -i http://notes.localhost/ | head -n 1; curl -s http://notes.localhost/ | grep -o -E '<h1>[^<]*</h1>|<p>[^<]*</p>'
```

```text
HTTP/1.1 200 OK
<h1>Notes</h1>
<p>PostgreSQL 18.7 (Debian 18.7-1.pgdg13+5) on x86_64-pc-linux-gnu, compiled by gcc (Debian 14.2.0-19) 14.2.0, 64-bit</p>
```

The API still answers under its prefix:

```console
$ curl -s http://notes.localhost/api/db | jq
```

```text
{
  "version": "PostgreSQL 18.7 (Debian 18.7-1.pgdg13+5) on x86_64-pc-linux-gnu, compiled by gcc (Debian 14.2.0-19) 14.2.0, 64-bit"
}
```

`slipfork ps` now shows the front's route on the production shape:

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
```

## Put dev back

### 11. Reset the features and boot

Reset the switches, then boot again:

<!-- journey: assert dev-off `notes.localhost` `/` `<h1>Notes</h1>` `/api/db` `PostgreSQL` -->
```console
$ slipfork features reset
```

```text
   FEATURE  STATE   IMPLIES
●  dev      active
next: run `slipfork up` to apply these features
```

```console
$ slipfork up
```

```text
✓ [1/7] image     api           cached  6ms
✓ [2/7] image     front         cached  5ms
✓ [3/7] resource  pg            ready  130ms
✓ [4/7] setup     uv sync       ready  294ms
✓ [5/7] setup     pnpm install  ready  1.5s
✓ [6/7] start     web           ready  @uv run uvicorn app:api --reload --host 0.0.0.0 --port 8000  999ms
✓ [7/7] start     front         ready  @pnpm exec vite dev --host 0.0.0.0 --port 5173  790ms
✓ Ready -> http://notes.localhost
```

## Check your files

Your project should now match these files. All of them are complete:

```forkfile title="Forkfile"
# forkfile: 0.1

postgres pg {
    database app_db
}

env common {
    DATABASE_URL = app_db.url
}

image api {
    use env common
    # with dev on, the dev stage builds; with it off, the last stage (prod) builds
    on dev: stage dev

    service web {
        port 8000
        route /api

        # --reload restarts uvicorn when the mounted checkout changes
        on dev: run: @uv run uvicorn app:api --reload --host 0.0.0.0 --port $port
    }
}

image front {
    # the API's address inside the world, read by the server at runtime
    env {
        API_URL = web.private_url
    }
    # with dev on, the dev stage builds; with it off, the last stage (prod) builds
    on dev: stage dev

    service front {
        port 5173
        route /

        # dev runs Vite; with dev off, the image's own command serves the built front
        on dev: run: @pnpm exec vite dev --host 0.0.0.0 --port $port
    }
}
```

```dockerfile title="front/Dockerfile"
# the shared base: Node with the pnpm the project pins, no project code
FROM node:22-slim AS base
RUN corepack enable

# installs libatomic.so.1 for the Node version pnpm downloads
RUN apt-get update && apt-get install -y --no-install-recommends libatomic1

# dev mounts your live checkout at /project
FROM base AS dev
WORKDIR /project

# prod is the last stage: it bakes the code in and builds the server
FROM base AS prod
WORKDIR /app
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml ./
RUN pnpm install --frozen-lockfile
COPY . .
RUN pnpm build
CMD ["node", "build"]
```

```text title="front/.dockerignore"
node_modules
.svelte-kit
build
```

```ts title="front/src/env.ts"
import { defineEnvVars } from '@sveltejs/kit/env';
import { building } from '$app/env';

// declares the variables the front reads at runtime; the Forkfile sets API_URL on the front
export const variables = defineEnvVars({
  API_URL: {
    description: "the API's address inside the world, set by the Forkfile",
    schema: (value) => {
      // the build runs the app once without the Forkfile, so only a running front requires it
      if (value === undefined && !building) throw new Error('API_URL is set by the Forkfile');
      return value;
    }
  }
});
```

## What's next?

You have one Forkfile that runs the API and the front in two shapes, and a fork that tests a change beside them.

[Part 7](part-7.md) puts two AI agents to work on `notes` at once, each in a fork of its own. When you're ready for more, read the [Forkfile reference](../forkfile.md) for resources, routes, hooks and secrets, or the [CLI reference](../cli.md) for every verb.
