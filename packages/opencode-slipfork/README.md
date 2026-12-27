# `@offworldnexus/opencode-slipfork`

Parallel agents on one checkout collide on files, ports, and databases. This OpenCode V2 plugin turns each worktree made through OpenCode into its own Btrfs fork of the running Slipfork world — code, dependencies, and live PostgreSQL/S3 state — behind one `http://<fork>--<world>.localhost` URL.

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

Right after the server starts, `No plugins found` can appear while the plugin loads; run the command again. Boot the parent world once per project with `slipfork up`.

## What the plugin adds

A session does not get a fork when it starts. A worktree made in OpenCode, or by the agent with `worktree_create`, becomes a fork. A session that calls `worktree_create` stays in its own folder until it moves (`session.move`).

```mermaid
flowchart LR
  Make["Worktree made in OpenCode or by worktree_create"] -->|"slipfork fork <fork>"| CoW["<project>/.forks/<fork>"]
  CoW --> URL["http://<fork>--<world>.localhost"]
  Session["OpenCode session"] --> Shell["shell create.before"]
  Shell --> Env["SLIPFORK_WORLD + SLIPFORK_URL"]
  Session -->|"acts on the world of its folder"| Tools["slipfork_* tools"]
  Remove["OpenCode removes the worktree"] -->|"slipfork drop <fork> (-f only when OpenCode forces)"| Dropped["fork dropped, or refused with a next: command"]
```

Inside a fork checkout the plugin exports `SLIPFORK_WORLD` and `SLIPFORK_URL` so your shell commands and previews can target the fork. Restarting OpenCode, saving its config or updating the plugin never drops a fork. When OpenCode removes a worktree, the plugin runs `slipfork drop` with OpenCode's own `force` flag and adds none. `slipfork status` lists the forks that remain.

The plugin adds five tools that act on the world of their session's folder: `slipfork_exec`, `slipfork_logs`, `slipfork_status`, `slipfork_up` and `slipfork_restart`. None takes a project, fork, world or path input. With one service, `slipfork_exec`, `slipfork_logs` and `slipfork_restart` take an optional `service` that defaults to it; with several services, `slipfork_exec` and `slipfork_logs` require one. A result names its exit code, and the service, its state, URL and folder when the call knows them. `slipfork_up` and `slipfork_restart` also list each service's state. A service that started before your last edit gets the restart call that loads it. The contract is in [`specs/agent-tools.md`](../../specs/agent-tools.md). The plugin adds these tools and the fork hooks above. It configures nothing else in OpenCode.

!!! warning "Forks stay until removed"
    Commit work you need to keep. A fork goes only when OpenCode removes its worktree or you run `slipfork drop`, and the plugin passes `-f` only when OpenCode's own removal forces it. A fork whose commits exist only in it is refused and stays on disk. Opening a fork never removes it.

## Remedies

The plugin surfaces Slipfork's own `message` + `next:` remedy verbatim — a non-Btrfs project points at the mount fix, a dirty checkout points at `--force`. When a failure carries no decoded remedy, run `slipfork doctor`; when `slipfork` is not found, install it or use the `binary` object form shown in [Install](#install).
