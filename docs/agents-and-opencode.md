# Agents & OpenCode

Parallel agents editing one checkout collide on files, ports and databases. This plugin gives every
OpenCode session its own Btrfs fork — code, dependencies and live data — behind its own URL.

## Install

Clone Slipfork, install the plugin's dependencies with `bun`, then point OpenCode at the checkout.

```console
$ git clone https://github.com/OffworldNexus/slipfork
$ cd slipfork/packages/opencode-slipfork && bun install
```

```jsonc
// .opencode/opencode.jsonc
{
  "plugins": ["/absolute/path/to/slipfork/packages/opencode-slipfork"]
}
```

Use the absolute path of your clone. The checkout must stay where it is, because the config points at it; `git pull` and `bun install` in that folder update the plugin.

If `slipfork` is not on `PATH`, use the object form and set `binary` to its absolute path:

```jsonc
// .opencode/opencode.jsonc
{
  "plugins": [
    {
      "package": "/absolute/path/to/slipfork/packages/opencode-slipfork",
      "options": { "binary": "/absolute/path/to/slipfork" }
    }
  ]
}
```

Check that OpenCode loads the plugin by running this in your project. It prints a `slipfork` row whose path is your checkout.

```console
$ opencode plugin list
```

Right after the server starts, `No plugins found` can appear while the plugin loads; run the command again.

Boot the parent world once with `slipfork up`. The plugin drives the `slipfork` binary already on
your `PATH`, so it adds no second CLI and no embedded world logic.

```mermaid
sequenceDiagram
  autonumber
  participant O as OpenCode session
  participant P as @slipfork/opencode
  participant C as slipfork CLI
  participant D as per-user daemon
  O->>P: worktree.transform create
  P->>C: slipfork fork billing-api --json
  C->>D: fork request
  D-->>C: fork, world, project, url
  C-->>P: JSON document
  P-->>O: .forks/billing-api and its URL
  O->>P: shell hook create.before
  Note over P: adds SLIPFORK_WORLD and SLIPFORK_URL to the command env
  O->>P: plugin unload
  P->>C: slipfork drop billing-api (no -f)
  Note over P,C: a refusal keeps the fork and warns with its next: command
```

## What each hook does

| Hook | When it runs | Effect |
| :--- | :--- | :--- |
| `ctx.worktree.transform` | OpenCode creates, lists or removes a worktree | `slipfork fork <name>`, `slipfork status`, `slipfork drop` |
| `ctx.shell.hook("create.before")` | Before a shell command starts | Adds `SLIPFORK_WORLD` and `SLIPFORK_URL`; never rewrites the command |
| `ctx.session.hook("context")` | A session attaches | Appends one line naming its world and URL |
| Plugin unload (its scope closes) | `slipfork drop` for each fork this plugin created, never with `-f`; a refusal keeps the fork and warns |

The plugin keeps one rule the CLI cannot know: it drops only forks it created. A session that merely
opens an existing `.forks/<name>` checkout never destroys it.

The plugin never drops on idle. OpenCode goes idle after every reply, and a dropped fork is never restored.

## Environment inside a fork

| Name | Value | Use |
| :--- | :--- | :--- |
| `SLIPFORK_WORLD` | `billing-api--acme-shop` | Target the fork world in a script or preview |
| `SLIPFORK_URL` | `http://billing-api--acme-shop.localhost` | Open or curl the fork directly |

The child process inherits only `PATH`, `SYSTEMROOT`, `HOME`, `XDG_RUNTIME_DIR`, `XDG_STATE_HOME` and `XDG_DATA_HOME`.
When `slipfork` is not on `PATH`, set the plugin's `binary` option to its absolute path; [Install](#install) shows the object form.

## Fork, work, drop

```console
$ slipfork fork billing-api
✓ billing-api (4.9s) -> http://billing-api--acme-shop.localhost
$ slipfork status
● acme-shop    ~/projects/acme-shop
  └─ http://acme-shop.localhost
     └─ /  ->  web  running

● billing-api  ~/projects/acme-shop/.forks/billing-api  ← acme-shop
  └─ http://billing-api--acme-shop.localhost
     └─ /  ->  web  running
$ slipfork drop billing-api
```

`slipfork fork --json` reports `snapshot_ms` (the CoW clone) and `elapsed_ms` (the whole boot), so you can see the snapshot separately from the boot.

`slipfork drop` refuses a fork that holds commits only it keeps: a commit that its local branches, tags, stash entries or `HEAD` reach, and that no remote-tracking ref of the fork and no ref, stash entry or `HEAD` of the project reaches. Pushed work is safe. The refusal prints one `next:` git command that stores those commits in the project. At plugin unload the plugin calls `slipfork drop` without `-f`, so such a fork stays on disk and the plugin prints the refusal and its `next:` command as a warning. When OpenCode removes the worktree, the plugin passes on OpenCode's own `force` flag and no other.

On the 4-vCPU reference VM, the snapshot typically takes a few hundred milliseconds (median about `230ms`), and it stays in the same order of magnitude as the project grows (asserted: the fork is a copy-on-write subvolume, and a checkout 128x larger costs at most 10x as much). A real 8-component `uvicorn --reload` + `vite dev` stack takes a `~6-7s` median end to end on the 4-vCPU dev VM (ceiling `< 15.0s`), and the app's own start-up (uvicorn bind, vite first requests) dominates that time.

A fork inherits the world's pod envs (`envs/`: the `uv` venv and each pod's own `node_modules`), input stamps and the live database snapshot, so the first
command in the new checkout does not install anything. `slipfork drop` stops the fork world before it
deletes the snapshots.

!!! warning "Forks are ephemeral"

    A fork is a snapshot taken at create time, and the plugin drops the ones it created when OpenCode
    unloads it. A fork whose commits exist only in it stays on disk with a warning, so commit work you
    need to keep, and pass `-f` to `slipfork drop` only when you mean to discard it.

## When the plugin refuses

The plugin surfaces the CLI's own `message` and `next:` line verbatim. A non-Btrfs project points at
the mount fix, and a dirty checkout is refused until you add `-f` to `slipfork drop`.

| Symptom | Next |
| :--- | :--- |
| Plugin warns it found no `slipfork` binary | Install Slipfork, or set the `binary` option |
| A fork checkout has no running world | Boot it by name (block below) |
| CLI failure with no decoded remedy | Run the doctor (block below) |

**No running world.** Boot the fork by its name.

```bash
slipfork up <name>
```

**No decoded remedy.** The doctor names the failing row and its remedy.

```bash
slipfork doctor
```

!!! info "One plugin, many sessions"

    Each session gets its own checkout and URL, and the parent world keeps serving. Fork names are
    branch-shaped, so `slipfork status` reads like a git branch list.

## Sandboxed agents

A session that edits a fork can still reach past it: a shell command can run any program on the host, and an agent can read or write outside its checkout. Sandbox mode narrows each session to its own fork.

Turn it on with `"sandbox": true` in the plugin's options, and use the shipped profile. Copy the profile into the project, then replace its two placeholders:

```bash
cd /absolute/path/to/your/project
mkdir -p .opencode
sed -e 's|__PLUGIN_PACKAGE__|/absolute/path/to/slipfork/packages/opencode-slipfork|' \
    -e "s|__SLIPFORK_BINARY__|$(command -v slipfork)|" \
    /absolute/path/to/slipfork/packages/opencode-slipfork/profiles/sandbox.opencode.jsonc \
    > .opencode/opencode.jsonc
```

The profile holds the plugin entry and the permission rules. OpenCode applies the last matching rule, so keep the order.

In a sandboxed session, the five tools below work on the session's own fork. None takes a project, fork, world or path.

| Tool | Does |
| :--- | :--- |
| `slipfork_exec` | Runs one command in the fork's world: tests, installs, scripts |
| `slipfork_logs` | Shows the last lines of one service's log |
| `slipfork_status` | Shows the fork's world name, URL and path |
| `slipfork_up` | Boots or reconciles the fork's world |
| `slipfork_restart` | Restarts one service, or all of them |

`read`, `glob`, `grep`, `edit` and `write` stay for files in the checkout. Every other tool and MCP server is removed from the session.

`shell` runs one plain git command on the host: `git status`, `git diff`, `git log`, `git add`, `git commit -m`, `git switch -c` or `git push origin <branch>`. It also runs `gh pr create`, `gh pr view` and `gh pr checks`.

```mermaid
flowchart LR
    S[Sandboxed session] --> T[slipfork_* tools]
    T --> W[Fork world]
    S --> SH[shell]
    SH --> G[Host git and gh]
```

The plugin checks each request itself, whatever the profile says. It refuses a tool, a git option or a `gh` form outside the list, and each refusal names the call to make instead. It checks resolved paths itself.

!!! warning "Limits"

    - `git push` runs on the host with your credentials. Use a token scoped to this repository, and protect the main branch.
    - The world has internet access.
    - A process in a service can still write into the checkout, including `.git` and `.opencode`. The plugin does not stop that yet ([#371](https://github.com/OffworldNexus/slipfork/issues/371)).
    - `gh pr create`, `gh pr view` and `gh pr checks` run with the host's GitHub login. They have not been tried against GitHub yet.
    - Changes to `.opencode/` and the OpenCode config are not held for an owner's review yet, so review them before you merge ([#417](https://github.com/OffworldNexus/slipfork/issues/417)).
    - The agent is told to restart a service after a change. Nothing enforces the restart.

## Where next

* [Under the hood](under-the-hood.md) — why a fork is a snapshot and not a copy.
* [CLI](cli.md) — `fork`, `drop`, `status` and the tree contract.
* [Troubleshooting](troubleshooting.md) — non-Btrfs, dirty checkout and daemon failures.
