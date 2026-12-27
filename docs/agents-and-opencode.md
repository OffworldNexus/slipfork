# Agents & OpenCode

Parallel agents editing one checkout collide on files, ports and databases. This plugin turns a worktree made through OpenCode into a Slipfork fork: its own code, dependencies and live data, behind its own URL.

Checked with OpenCode 2.6.7.

For one recipe that lets an agent work in its own fork and open a pull request, read [part 7 of the tutorial](tutorial/part-7.md).

## The big picture

A session does not get a fork just by starting. A fork exists only when a worktree is made, and then it has its own folder, its own running world and its own copy of the data.

You make forks from the interface: a new worktree, and a session in it.

If the agent makes a worktree on its own, is that a fork too? With `worktree_create`, yes, but its session stays where it was until it moves. With `git worktree add`, no.

```mermaid
flowchart LR
  subgraph project["Project folder: acme-shop"]
    main["Main world<br/>acme-shop.localhost"]
  end
  subgraph forks["Forks in .forks/"]
    billing["Fork billing-api<br/>own checkout, world and data<br/>billing-api--acme-shop.localhost"]
    search["Fork search<br/>own checkout, world and data<br/>search--acme-shop.localhost"]
  end
  s1["Session 1<br/>in project folder"] -->|"tools act on"| main
  s2["Session 2<br/>in .forks/billing-api"] -->|"tools act on"| billing
  s3["Session 3<br/>still in project folder"] -->|"tools act on"| main
  s3 -.->|"made by worktree_create"| search
```

### Who makes a fork

| Who makes the worktree | What you get | Where the session is |
| :--- | :--- | :--- |
| You, in OpenCode | A fork | In the new worktree. Its tools act on the fork |
| The agent, with `worktree_create` | A fork | Where it was. Its tools act on the old folder's world until it moves (`session.move`) |
| You, with `slipfork fork <name>` | A fork, listed by `slipfork status` and OpenCode's worktree list | No session. Start one in the fork's folder |
| Plain `git worktree add` | A checkout only. No fork, no world | Project folder: tool calls run on the main world and name the worktree as having no world. Inside it: every `slipfork_*` tool refuses and names `worktree_create` |

- Scripts get the first row from `opencode run --worktree=<name> '<request>'`.
- `worktree_create` fails while the project's world is down. Start it first with `slipfork up`.
- A fork that `worktree_create` makes from inside another fork still starts from the project folder, not from that fork.
- The plugin adds tools and fork hooks. It configures nothing else in OpenCode.

### What a session acts on

A session acts on the folder it is in. The project folder means the main world. A fork's folder means that fork's world.

Making a worktree never moves a session that is already open. That session stays in its folder, and its tools keep acting on that world, until you move it.

Moving a session to another folder changes which world its `slipfork_*` tools act on. Subagents work in the folder their parent was in when it started them, so they act on the same world.

### Who removes a fork, and when

A fork is removed only when someone asks:

- You remove its worktree in OpenCode.
- The agent calls `worktree_remove`. OpenCode checks its `edit` permission, which by default allows without asking.
- You run `slipfork drop <name>`.

Restarting OpenCode, saving its config, updating the plugin or ending a session removes nothing. The plugin remembers nothing, so after a restart `slipfork status` lists the forks that remain. A fork whose commits exist only in it is refused unless forced. See [Fork, work, drop](#fork-work-drop).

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

`slipfork drop` refuses a fork that holds commits only it keeps: a commit that its local branches, tags, stash entries or `HEAD` reach, and that no remote-tracking ref of the fork and no ref, stash entry or `HEAD` of the project reaches. Pushed work is safe. The refusal prints one `next:` git command that stores those commits in the project. When OpenCode removes the worktree, the plugin passes on OpenCode's own `force` flag and no other, so such a fork stays on disk and the error OpenCode shows carries that `next:` command.

On the 4-vCPU reference VM, the snapshot typically takes a few hundred milliseconds (median about `230ms`), and it stays in the same order of magnitude as the project grows (asserted: the fork is a copy-on-write subvolume, and a checkout 128x larger costs at most 10x as much). A real 8-component `uvicorn --reload` + `vite dev` stack takes a `~6-7s` median end to end on the 4-vCPU dev VM (ceiling `< 15.0s`), and the app's own start-up (uvicorn bind, vite first requests) dominates that time.

A fork inherits the world's pod envs (`envs/`: the `uv` venv and each pod's own `node_modules`), input stamps and the live database snapshot, so the first
command in the new checkout does not install anything. `slipfork drop` stops the fork world before it
deletes the snapshots.

!!! warning "Forks stay until removed"

    A fork is a snapshot taken at create time, and it stays on disk until you remove it: remove its
    worktree in OpenCode, or run `slipfork drop <name>`. Restarting OpenCode does not remove it. A fork
    whose commits exist only in it is refused, so commit work you need to keep, and pass `-f` to
    `slipfork drop` only when you mean to discard it.

## Environment inside a fork

| Name | Value | Use |
| :--- | :--- | :--- |
| `SLIPFORK_WORLD` | `billing-api--acme-shop` | Target the fork world in a script or preview |
| `SLIPFORK_URL` | `http://billing-api--acme-shop.localhost` | Open or curl the fork directly |

The child process inherits only `PATH`, `SYSTEMROOT`, `HOME`, `XDG_RUNTIME_DIR`, `XDG_STATE_HOME` and `XDG_DATA_HOME`.
When `slipfork` is not on `PATH`, set the plugin's `binary` option to its absolute path; [Install](#install) shows the object form.

## Agent tools

The plugin adds five tools. Each one acts on the world of the folder its session is in, and none takes a project, fork, world or path input. With one service, `slipfork_exec`, `slipfork_logs` and `slipfork_restart` take an optional `service` that defaults to it. With several services, `slipfork_exec` and `slipfork_logs` require one.

| Tool | Does |
| :--- | :--- |
| `slipfork_exec` | Runs one command in the fork's service, such as tests, installs or scripts. The command starts in the service's folder of the checkout; relative paths apply only inside that command, and the file tools see the whole checkout |
| `slipfork_logs` | Shows the last 100 lines of one service's log |
| `slipfork_status` | Shows the world, and each service's state, URL and folder |
| `slipfork_up` | Boots or reconciles the fork's world, and applies a Forkfile or Dockerfile change. It also lists each service's state |
| `slipfork_restart` | Restarts one service, so it loads edited code, or all of them. It also lists each service's state |

Each result starts its facts line with the exit code, and adds the service, its state, its URL and the folder it ran in when the call knows them, then at most one `next:` call. A service that started before your last edit is named with the restart call that loads it. The full contract is in the repository's `specs/agent-tools.md`.

!!! note "Who can write a fork's checkout"

    A service in a fork's world cannot write the fork's `.git`, with or without a `CODEOWNERS` file, so run git on the host. Files that `CODEOWNERS` gives an owner are read-only in the fork's world too, unless the fork was made with that owner's `--as` identity; the plugin's forks pass none, so those files stay read-only there. Files with no owner stay writable. Services in the main world write their checkout as before.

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

## Internals

This section explains how the plugin plugs into OpenCode. You do not need it to use Slipfork.

### Hook sequence

```mermaid
sequenceDiagram
  autonumber
  participant O as OpenCode session
  participant P as @offworldnexus/opencode-slipfork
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
  O->>P: worktree.transform remove
  P->>C: slipfork drop billing-api (-f only if OpenCode forces)
  Note over P,C: a refusal is an error that keeps the fork and carries its next: command
  Note over O,P: restart, config save or plugin update drops nothing
```

### What each hook does

| Hook | When it runs | Effect |
| :--- | :--- | :--- |
| `ctx.worktree.transform` | OpenCode creates, lists or removes a worktree | `slipfork fork <name>`, `slipfork status`, `slipfork drop` |
| `ctx.shell.hook("create.before")` | Before a shell command starts | Adds `SLIPFORK_WORLD` and `SLIPFORK_URL`; never rewrites the command |

The plugin has no unload hook and no idle hook. That is why restarts, config saves, plugin updates and idle time never remove a fork.

## Where next

* [Under the hood](under-the-hood.md) — why a fork is a snapshot and not a copy.
* [CLI](cli.md) — `fork`, `drop`, `status` and the tree contract.
* [Troubleshooting](troubleshooting.md) — non-Btrfs, dirty checkout and daemon failures.
