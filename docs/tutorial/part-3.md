# Writing your first Slipfork world, part 3

This tutorial begins where part 2 left off. In this part we add a SvelteKit front end, give it a page of its own and put it on the same domain as the API.

## The front end

Let's scaffold the front end inside `notes` with the SvelteKit CLI. The flags skip every prompt and install nothing yet; we install in a moment:

```console
$ npx sv create front --template minimal --types ts --no-add-ons --no-install --package-manager pnpm
```

sv creates a `front` folder with a minimal SvelteKit app in TypeScript. It is a second project inside the first, with its own `package.json`.

### Install the dependencies

sv already wrote `front/pnpm-workspace.yaml` when it created the app, so there is nothing to add:

```yaml title="notes/front/pnpm-workspace.yaml"
engineStrict: true
allowBuilds:
  esbuild: true
```

`engineStrict` makes pnpm refuse a Node or pnpm version the project does not support. `allowBuilds` is pnpm's allow-list for dependency build scripts, which pnpm blocks by default; sv has already approved esbuild's.

Install the front's dependencies once:

```console
$ pnpm --dir front install
```

pnpm writes `pnpm-lock.yaml`, and every later boot installs from it.

!!! note "Philosophy"

    The front keeps its own `node_modules`, inside the world, and never shares your checkout's copy. A host pnpm add still reaches the pods on the next boot, because the world re-installs from the lockfile.

### Give the front its image

Create a file `notes/front/Dockerfile` with the following content:

```dockerfile title="notes/front/Dockerfile"
# Node runs the Vite dev server
FROM node:22-slim

# enables pnpm for the image
RUN corepack enable

# the front's checkout is mounted here
WORKDIR /project/front
```

The front's image is Node, as the API's image is Python. corepack turns on the pnpm version the project pins, so the pod runs the same pnpm that the lockfile was written with.

### Route the domain

Now the Forkfile grows a second image. Replace the contents of `notes/Forkfile` with the following:

```forkfile title="notes/Forkfile"
# forkfile: 0.1

postgres pg {
    # the database is created inside the pg pod
    database app_db
}

env common {
    # known once the pg pod is ready
    DATABASE_URL = app_db.url
}

image notes . {
    use env common

    service web {
        port 8000
        # /api and everything under it reach the API, prefix kept
        route /api

        # @uv installs the lockfile once per image, then runs uvicorn from it
        run: @uv run uvicorn app:api --host 0.0.0.0 --port $port
    }
}

image frontend ./front {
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

Your project should now look like:

```text
notes
├── Dockerfile
├── Forkfile
├── README.md
├── app.py
├── front
│   ├── Dockerfile
│   ├── README.md
│   ├── package.json
│   ├── pnpm-lock.yaml
│   ├── pnpm-workspace.yaml
│   ├── src
│   ├── static
│   ├── tsconfig.json
│   └── vite.config.ts
├── pyproject.toml
├── src
│   └── notes
└── uv.lock

6 directories, 13 files
```

### Write the front's page

The scaffold's page is a placeholder, so let's replace it with one of our own. Create `notes/front/src/routes/+page.svelte` with the following content:

```svelte title="notes/front/src/routes/+page.svelte"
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
✓ [1/7] image     notes         cached  31ms
✓ [2/7] image     frontend      cached  17ms
✓ [3/7] resource  pg            ready  758ms
→ [5/7] setup     pnpm install  running
  ┃ ! Corepack is about to download https://registry.npmjs.org/pnpm/-/pnpm-12.26.0.tgz
  ┃ Downloading the pnpm 12.26.0 binary for linux-x64...
  │ Progress: resolved 1, reused 0, downloaded 0, added 0
  │ Packages are copied from the content-addressable store to the virtual store.
  │   Content-addressable store is at: /opt/slipfork/cache/node/pnpm/v11
  │   Virtual store is at:             node_modules/.pnpm
  │ Progress: resolved 54, reused 53, downloaded 1, added 54, done
  │ Packages: +54 (98% reused)
  │ ↓+++++++++++++++++++++++++++++++++++++++++++++++++++++
→ [4/7] setup     uv sync       running
  ┃ Resolved 18 packages in 4ms
  ┃ Checked 17 packages in 0.43ms
  │ ✓ Lockfile passes supply-chain policies
  │ ✓ 1 project script ran: . prepare
  │ · Lockfile is up to date, resolution step is skipped
  │ Done in 4.8s using pnpm v12.26.0
✓ [5/7] setup     pnpm install  ready  9.7s
✓ [4/7] setup     uv sync       ready  12.0s
→ [7/7] start     front         running  @pnpm exec vite dev --host 0.0.0.0 --port 5173
  │ 9:09:32 AM [vite] (ssr) connected.
  │ 9:09:32 AM [vite] (client) Forced re-optimization of dependencies
  │   VITE v8.4.1  ready in 3201 ms
  │   ➜  Local:   http://localhost:5173/
  │   ➜  Network: http://10.0.2.100:5173/  tap0
✓ [7/7] start     front         ready  @pnpm exec vite dev --host 0.0.0.0 --port 5173  4.0s
→ [6/7] start     web           running  @uv run uvicorn app:api --host 0.0.0.0 --port 8000
  ┃ INFO:     Started server process [1]
  ┃ INFO:     Waiting for application startup.
  ┃ INFO:     Application startup complete.
  ┃ INFO:     Uvicorn running on http://0.0.0.0:8000 (Press CTRL+C to quit)
✓ [6/7] start     web           ready  @uv run uvicorn app:api --host 0.0.0.0 --port 8000  3.4s
✓ Ready -> http://notes.localhost
```

What happened is this:

* Slipfork used the cached images.
* It installed each image's dependencies once, from its lockfile.
* It started `web` and `front` in their own pods.
* It routed `/api` to `web` and the rest of the domain to `front`.

The API still answers under its prefix. Ask for the key you wrote in part 2:

```console
$ curl -s http://notes.localhost/api/db | grep -o '"version":"PostgreSQL'
```

```text
"version":"PostgreSQL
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
