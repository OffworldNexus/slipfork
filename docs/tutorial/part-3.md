# Writing your first Slipfork world, part 3

This tutorial begins where part 2 left off. In this part we add a SvelteKit front end, give it a page of its own and put it on the same domain as the API.

## The front end

Let's scaffold the front end inside the project folder with the SvelteKit CLI. It needs Node.js 22, which ships `npx`. The flags skip every prompt and install nothing yet, because the world installs the dependencies on the first boot:

```console
$ npx sv create front --template minimal --types ts --no-add-ons --no-install --package-manager pnpm
```

sv creates a `front` folder with a minimal SvelteKit app in TypeScript. It is a second project inside the first, with its own `package.json`.

### Install the dependencies

sv already wrote `front/pnpm-workspace.yaml` when it created the app, so there is nothing to add:

```yaml title="front/pnpm-workspace.yaml"
engineStrict: true
allowBuilds:
  esbuild: true
```

`engineStrict` makes pnpm refuse a Node or pnpm version the project does not support.

`allowBuilds` is pnpm's allow-list for dependency build scripts, and sv has already approved esbuild's build script. pnpm runs inside the world, which installs into its own `node_modules` rather than the checkout's, so this is the approval the world's install uses.

You don't run `pnpm install` on the host. The first boot below runs it inside the world, and it writes `front/pnpm-lock.yaml` into your checkout, so every later boot installs from that lockfile.

!!! note "Philosophy"

    The world installs the front's dependencies into its own store, and the pods use that installed copy instead of a `node_modules` in your checkout.

### Give the front its image

Create a file `front/Dockerfile` with the following content:

```dockerfile title="front/Dockerfile"
# Node runs the Vite dev server
FROM node:22-slim

# enables pnpm for the image
RUN corepack enable

# the front's checkout is mounted here
WORKDIR /project
```

The front's image is Node, as the API's image is Python. corepack turns on the pnpm version the project pins, so the pod runs the same pnpm that the lockfile was written with.

### Route the domain

Now the Forkfile grows a second image. Replace the contents of `Forkfile` with the following:

```forkfile title="Forkfile"
# forkfile: 0.1

postgres pg {
    # the database is created inside the pg pod
    database app_db
}

env common {
    # known once the pg pod is ready
    DATABASE_URL = app_db.url
}

image api api {
    use env common

    service web {
        port 8000
        # /api and everything under it reach the API, prefix kept
        route /api

        # @uv installs the lockfile once per image, then runs uvicorn from it
        run: @uv run uvicorn app:api --host 0.0.0.0 --port $port
    }
}

image front front {
    service front {
        port 5173
        # the catch-all route; the longest match wins, so /api still reaches web
        route /

        # @pnpm installs once per image, then runs Vite on the declared port
        run: @pnpm exec vite dev --host 0.0.0.0 --port $port
    }
}
```

`/api` goes to the API with its prefix kept; `/` goes to the front, and the longest match keeps `/api` away from it.

Your project should now look like, before the first boot:

```text
notes
├── .slipfork
│   ├── setup-80a961258cf2d05b.stamp
│   └── setup-writes.json
├── Forkfile
├── api
│   ├── .python-version
│   ├── Dockerfile
│   ├── README.md
│   ├── app.py
│   ├── pyproject.toml
│   ├── src
│   │   └── api
│   │       └── __init__.py
│   └── uv.lock
└── front
    ├── .gitignore
    ├── .vscode
    │   └── extensions.json
    ├── Dockerfile
    ├── README.md
    ├── package.json
    ├── pnpm-workspace.yaml
    ├── src
    │   ├── app.d.ts
    │   ├── app.html
    │   ├── lib
    │   │   ├── assets
    │   │   │   └── favicon.svg
    │   │   └── index.ts
    │   └── routes
    │       ├── +layout.svelte
    │       └── +page.svelte
    ├── static
    │   └── robots.txt
    ├── tsconfig.json
    └── vite.config.ts

12 directories, 25 files
```

### Write the front's page

The scaffold's page is a placeholder, so let's replace it with one of our own. Create `front/src/routes/+page.svelte` with the following content:

```svelte title="front/src/routes/+page.svelte"
<script lang="ts">
  import { onMount } from 'svelte';

  // shown until the browser has fetched the version from the API
  let version = 'loading...';

  onMount(async () => {
    // /api is routed to the API on this same origin, so no CORS and no absolute URL
    const res = await fetch('/api/db');
    version = (await res.json()).version;
  });
</script>

<h1>Notes</h1>
<p>{version}</p>
```

SvelteKit renders the page on the server first, so the `<h1>` is already in the HTML that curl receives. The fetch runs later, in the browser, and it asks `/api/db` on the same origin, which is why the page needs no CORS setup.

### Boot both images

Boot both images:

```console
$ slipfork up
```

```text
✓ [1/7] image     api           cached  30ms
✓ [2/7] image     front         cached  21ms
✓ [3/7] resource  pg            ready  1.3s
→ [5/7] setup     pnpm install  running
  ┃ ! Corepack is about to download https://registry.npmjs.org/pnpm/-/pnpm-12.26.0.tgz
→ [4/7] setup     uv sync       running
  ┃ Resolved 18 packages in 4ms
  ┃ Checked 17 packages in 0.49ms
✓ [4/7] setup     uv sync       ready  1.7s
  ┃ Downloading the pnpm 12.26.0 binary for linux-x64...
→ [6/7] start     web           running  @uv run uvicorn app:api --host 0.0.0.0 --port 8000
  ┃ INFO:     Started server process [1]
  ┃ INFO:     Waiting for application startup.
  ┃ INFO:     Application startup complete.
  ┃ INFO:     Uvicorn running on http://0.0.0.0:8000 (Press CTRL+C to quit)
✓ [6/7] start     web           ready  @uv run uvicorn app:api --host 0.0.0.0 --port 8000  4.3s
  │ Progress: resolved 0, reused 1, downloaded 0, added 0
  │ Packages are copied from the content-addressable store to the virtual store.
  │   Content-addressable store is at: /opt/slipfork/cache/node/pnpm/v11
  │   Virtual store is at:             node_modules/.pnpm
  │ [WARN] These package permissions matched no dependency: esbuild. The permissions are kept for future installs.
  │ Progress: resolved 53, reused 53, downloaded 0, added 53, done
  │ Packages: +53 (100% reused)
  │ +++++++++++++++++++++++++++++++++++++++++++++++++++++
  │ ✓ 1 project script ran: . prepare
  │ · 2 dependencies have newer versions: @sveltejs/adapter-auto and typescript (see "pnpm outdated")
  │ Done in 4.7s using pnpm v12.26.0
✓ [5/7] setup     pnpm install  ready  12.1s
→ [7/7] start     front         running  @pnpm exec vite dev --host 0.0.0.0 --port 5173
  │ 3:30:23 PM [vite] (ssr) connected.
  │ 3:30:24 PM [vite] (client) Forced re-optimization of dependencies
  │   VITE v8.4.1  ready in 3223 ms
  │   ➜  Local:   http://localhost:5173/
  │   ➜  Network: http://10.0.2.100:5173/  tap0
✓ [7/7] start     front         ready  @pnpm exec vite dev --host 0.0.0.0 --port 5173  3.9s
✓ Ready -> http://notes.localhost
```

What happened is this:

* Slipfork used the cached `api` and `front` images.
* The front's `pnpm install` ran inside the world and wrote `front/pnpm-lock.yaml` into your checkout.
* It installed the API's dependencies from `api/uv.lock` with `uv sync`.
* It started `web` and `front` in their own pods.
* It routed `/api` to `web` and the rest of the domain to `front`.

The API still answers under its prefix. Ask for the key you wrote in part 2:

```console
$ curl -s http://notes.localhost/api/db | jq
```

```text
{
  "version": "PostgreSQL 18.7 (Debian 18.7-1.pgdg13+5) on x86_64-pc-linux-gnu, compiled by gcc (Debian 14.2.0-19) 14.2.0, 64-bit"
}
```

Go to `http://notes.localhost/` and you should see Notes, with the version from `/api/db` under the heading once the browser has run the fetch. The server sends the heading in its first response, so curl can check it too:

```console
$ curl -s http://notes.localhost/ | grep -o '<h1>Notes</h1>'
```

```text
<h1>Notes</h1>
```

You'll see the heading that your page sends. It worked!

!!! question "Page not found?"

    If `/api/db` returns the front's page instead of JSON, the route for `/api` is missing or sits on the wrong service. Check that `route /api` is inside the `web` service.

Don't worry about the Vite configuration yet; the minimal template is enough for this tutorial.

When you're comfortable with two images on one domain and a page that talks to the API, read part 4 to switch the same world between a dev shape and a production shape.
