# Writing your first Slipfork world, part 3

This tutorial begins where part 2 left off. In this part we add a SvelteKit front end, give it a page of its own and put it on the same domain as the API.

## The front end

### 1. Scaffold the front

Create the front inside the project folder with the SvelteKit CLI. It needs Node.js 22 or later, which ships `npx`. `--yes` answers npx's own prompt, which asks to download `sv` the first time. The other flags skip every prompt of `sv` and install nothing, because the world installs the dependencies on the first boot:

```console
$ npx --yes sv create front --template minimal --types ts --no-add-ons --no-install --package-manager pnpm
```

```text
┌  Welcome to the Svelte CLI! (v1.12.1)
│
◆  Project created
│
...
└  You're all set!
```

sv creates a `front` folder with a minimal SvelteKit app in TypeScript. It is a second project inside the first, with its own `package.json`.

!!! note "Philosophy"

    You don't run `pnpm install` on the host. The first boot installs the front's dependencies inside the world, into the world's own store.

### 2. Declare the front's runtime

Create `front/Dockerfile` with this line. `node:22-slim` is the Node runtime for the Vite dev server:

```dockerfile title="front/Dockerfile"
# Node runs the Vite dev server
FROM node:22-slim
```

### 3. Enable pnpm and add libatomic

Add these lines after the `FROM` line. `corepack` turns on the pnpm version the project pins, and `libatomic1` adds the library that Node 26 needs, since `npx sv create` records your Node version in `front/package.json` and pnpm downloads that Node into the world:

<!-- journey: insert after `FROM node:22-slim` -->
```dockerfile title="front/Dockerfile"
# enables pnpm for the image
RUN corepack enable

# installs libatomic.so.1 for the Node version pnpm downloads
RUN apt-get update && apt-get install -y --no-install-recommends libatomic1
```

### 4. Set the front's working folder

Add these two lines at the end of `front/Dockerfile`. The front's checkout is mounted at this folder inside the world:

<!-- journey: append -->
```dockerfile title="front/Dockerfile"
# the front's checkout is mounted here
WORKDIR /project
```

### 5. Add the front image

Add this block below the closing `}` of `image api` in `Forkfile`. The `env` block gives the front `web.private_url`, the API's address inside the world, which is `http://127.0.0.1:8000`. That address never leaves the world:

<!-- journey: append -->
```forkfile title="Forkfile"
image front {
    # the API's address inside the world, read by the front's server at runtime
    env {
        API_URL = web.private_url
    }
}
```

### 6. Add the front service

Inside `image front`, before its closing `}`, add this service. It has no route yet, so the domain still answers with the API. `@pnpm` installs the front's Node dependencies once per image, then runs Vite on the declared port:

<!-- journey: insert end-of `image front {` lines `service front {` to `}` -->
```forkfile title="Forkfile"
image front {
    env {
        API_URL = web.private_url
    }

    service front {
        port 5173

        # @pnpm installs once per image, then runs Vite on the declared port
        run: @pnpm exec vite dev --host 0.0.0.0 --port $port
    }
}
```

`@pnpm` is the same managed install as `@uv` in [part 1](part-1.md), for the front's Node dependencies.

### 7. Boot the front

Boot the world. Only the ready rows are shown here:

```console
$ slipfork up
```

```text
✓ [1/7] image     api           cached  23ms
✓ [2/7] image     front         cached 2 · built 1  23ms
✓ [3/7] resource  pg            ready  128ms
✓ [4/7] setup     uv sync       ready  281ms
✓ [5/7] setup     pnpm install  ready  6.6s
✓ [6/7] start     web           ready  @uv run uvicorn app:api --host 0.0.0.0 --port 8000  814ms
✓ [7/7] start     front         ready  @pnpm exec vite dev --host 0.0.0.0 --port 5173  882ms
✓ Ready -> http://notes.localhost
```

The front's `pnpm install` ran inside the world, and `front` started in its own pod. `slipfork ps` lists it under `support`, because no route reaches it yet:

```console
$ slipfork ps
```

```text
● notes  ~/notes
  ├─ http://notes.localhost
  │  └─ /  ->  web  running
  └─ support
     ├─ service      front  running  @pnpm exec vite dev --host 0.0.0.0 --port $port
     └─ postgres 18  pg     running
        └─ app_db
```

The domain still answers with the API's index, because `web` still owns `/`:

```console
$ curl -s http://notes.localhost | head -c 60; echo
```

```text
{"app":"notes"}
```

### 8. Move the API to /api

In `service web`, change the `route /` line to these two lines. `/api` sends that prefix and everything under it to the API, and the prefix is kept:

<!-- journey: replace `route /` lines `# /api and everything under it reach the API, prefix kept` to `route /api` -->
```forkfile title="Forkfile"
    service web {
        port 8000
        # /api and everything under it reach the API, prefix kept
        route /api
        ...
    }
```

### 9. Give the front the catch-all route

Inside `service front`, add these two lines after `port 5173`. The catch-all `/` takes everything else, and the longest match wins, so `/api` still reaches `web`:

<!-- journey: insert after `port 5173` lines `# the catch-all route; the longest match wins, so /api still reaches web` to `route /` -->
```forkfile title="Forkfile"
    service front {
        port 5173
        # the catch-all route; the longest match wins, so /api still reaches web
        route /
        ...
    }
```

### 10. Boot the new routes

Boot the world:

```console
$ slipfork up
```

```text
✓ [1/7] image     api           cached  3ms
✓ [2/7] image     front         cached  2ms
✓ [3/7] resource  pg            ready  127ms
✓ [4/7] setup     uv sync       ready  262ms
✓ [5/7] setup     pnpm install  ready  1.6s
✓ [6/7] start     web           ready  @uv run uvicorn app:api --host 0.0.0.0 --port 8000  962ms
✓ [7/7] start     front         ready  @pnpm exec vite dev --host 0.0.0.0 --port 5173  795ms
✓ Ready -> http://notes.localhost
```

The API answers under its prefix. Ask for the `version` key you wrote in part 2:

```console
$ curl -s http://notes.localhost/api/db | jq
```

```text
{
  "version": "PostgreSQL 18.7 (Debian 18.7-1.pgdg13+5) on x86_64-pc-linux-gnu, compiled by gcc (Debian 14.2.0-19) 14.2.0, 64-bit"
}
```

### 11. Declare the front's variables

Create `front/src/env.ts` with this import:

```ts title="front/src/env.ts"
import { defineEnvVars } from '@sveltejs/kit/env';
```

Add these lines below it, with a blank line between. `defineEnvVars` declares the runtime variables the front reads. SvelteKit exposes only the variables a file declares, through `$app/env/private`:

<!-- journey: append -->
```ts title="front/src/env.ts"
// declares the variables the front reads at runtime; the Forkfile sets API_URL on the front
export const variables = defineEnvVars({
  API_URL: {
    description: "the API's address inside the world, set by the Forkfile"
  }
});
```

### 12. Add the server load

Create `front/src/routes/+page.server.ts` with these two lines. They import the `API_URL` value the Forkfile set:

```ts title="front/src/routes/+page.server.ts"
import { API_URL } from '$app/env/private';
import type { PageServerLoad } from './$types';
```

Add these lines below them. The load runs on the server for every request, so the version is in the first HTML response, and the browser never sees `API_URL`:

<!-- journey: append -->
```ts title="front/src/routes/+page.server.ts"
// runs on the server for every request, so the version is in the first HTML response
export const load: PageServerLoad = async ({ fetch }) => {
  // API_URL comes from the environment the Forkfile sets; the browser never sees it
  const res = await fetch(`${API_URL}/api/db`);
  const { version }: { version: string } = await res.json();
  return { version };
};
```

### 13. Use the data on the page

The scaffold's page has a heading and a paragraph with a link. In `front/src/routes/+page.svelte`, delete the scaffold's `<h1>Welcome to SvelteKit</h1>` line and its `<p>Visit ...</p>` line. Then add this script block at the top of the file:

<!-- journey: delete-prefix `<h1>Welcome to SvelteKit</h1>` -->
<!-- journey: delete-prefix `<p>Visit` -->
<!-- journey: prepend -->
```svelte title="front/src/routes/+page.svelte"
<script lang="ts">
  import type { PageProps } from './$types';

  // data is loaded on the server, so the version is already in the first HTML response
  let { data }: PageProps = $props();
</script>
```

Below the script, add the heading and the paragraph. The page renders the data the load returned, and it has no script that fetches anything:

<!-- journey: insert after `</script>` -->
```svelte title="front/src/routes/+page.svelte"
<h1>Notes</h1>
<p>{data.version}</p>
```

### 14. Check the page

Boot the world again:

```console
$ slipfork up
```

```text
• [1/1] world  notes  up to date  <1ms
✓ Ready -> http://notes.localhost
```

`up` answers up to date, because the front's dev server picks up the new files without a restart. Ask the front for its page and grep the two lines the page renders:

```console
$ curl -s http://notes.localhost/ | grep -o -E '<h1>[^<]*</h1>|<p>[^<]*</p>'
```

```text
<h1>Notes</h1>
<p>PostgreSQL 18.7 (Debian 18.7-1.pgdg13+5) on x86_64-pc-linux-gnu, compiled by gcc (Debian 14.2.0-19) 14.2.0, 64-bit</p>
```

The heading and the version came from the server, so they are in the first response, before any JavaScript runs. Open `http://notes.localhost/` in a browser and you will see the same page.

`slipfork env front` prints the variables the front's server reads. `API_URL` is the address of the API inside the world:

```console
$ slipfork env front
```

```text
API_URL = http://127.0.0.1:8000
```

## Check your files

Your project should now match these files. All of them are complete:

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
        # /api and everything under it reach the API, prefix kept
        route /api

        # @uv installs the lockfile once per image, then runs uvicorn from it
        run: @uv run uvicorn app:api --host 0.0.0.0 --port $port
    }
}

image front {
    # the API's address inside the world, read by the front's server at runtime
    env {
        API_URL = web.private_url
    }

    service front {
        port 5173
        # the catch-all route; the longest match wins, so /api still reaches web
        route /

        # @pnpm installs once per image, then runs Vite on the declared port
        run: @pnpm exec vite dev --host 0.0.0.0 --port $port
    }
}
```

```dockerfile title="front/Dockerfile"
# Node runs the Vite dev server
FROM node:22-slim

# enables pnpm for the image
RUN corepack enable

# installs libatomic.so.1 for the Node version pnpm downloads
RUN apt-get update && apt-get install -y --no-install-recommends libatomic1

# the front's checkout is mounted here
WORKDIR /project
```

```ts title="front/src/env.ts"
import { defineEnvVars } from '@sveltejs/kit/env';

// declares the variables the front reads at runtime; the Forkfile sets API_URL on the front
export const variables = defineEnvVars({
  API_URL: {
    description: "the API's address inside the world, set by the Forkfile"
  }
});
```

```ts title="front/src/routes/+page.server.ts"
import { API_URL } from '$app/env/private';
import type { PageServerLoad } from './$types';

// runs on the server for every request, so the version is in the first HTML response
export const load: PageServerLoad = async ({ fetch }) => {
  // API_URL comes from the environment the Forkfile sets; the browser never sees it
  const res = await fetch(`${API_URL}/api/db`);
  const { version }: { version: string } = await res.json();
  return { version };
};
```

```svelte title="front/src/routes/+page.svelte"
<script lang="ts">
  import type { PageProps } from './$types';

  // data is loaded on the server, so the version is already in the first HTML response
  let { data }: PageProps = $props();
</script>

<h1>Notes</h1>
<p>{data.version}</p>
```

`slipfork ps` now lists both routes:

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

When you're comfortable with two images on one domain and a page that gets its data from the API on the server, read [part 4](part-4.md) to fork the world and try two changes side by side.
