# `@slipfork/opencode`

Parallel agents on one checkout collide on files, ports, and databases. This OpenCode V2 plugin gives every session its own Btrfs fork of the running Slipfork world — code, dependencies, and live PostgreSQL/S3 state — behind one `http://<fork>--<world>.localhost` URL.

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

## What each session gets

```mermaid
flowchart LR
  Session["OpenCode session"] --> WT["worktree.transform"]
  WT -->|"slipfork fork <fork>"| CoW["<project>/.forks/<fork>"]
  CoW --> URL["http://<fork>--<world>.localhost"]
  Session --> Shell["shell create.before"]
  Shell --> Env["SLIPFORK_WORLD + SLIPFORK_URL"]
  Session --> Unload["plugin unload"]
  Unload -->|"slipfork drop <fork> (no -f)"| Dropped["fork dropped, or kept with a warning"]
```

Inside a fork checkout the plugin exports `SLIPFORK_WORLD` and `SLIPFORK_URL` so your shell commands and previews can target the fork. It also appends one context line naming the URL. When OpenCode unloads the plugin it drops the forks it created; a refused drop keeps the fork and prints the CLI's `next:` command as a warning. When OpenCode removes a worktree, the plugin runs `slipfork drop` with OpenCode's own `force` flag and adds none.

!!! warning "Forks are ephemeral"
    Commit work you need to keep. The plugin drops only forks it created, never on idle and never with `-f`. A fork whose commits exist only in it stays on disk after unload, with a warning. It never touches an existing `.forks/<name>` checkout.

## Remedies

The plugin surfaces Slipfork's own `message` + `next:` remedy verbatim — a non-Btrfs project points at the mount fix, a dirty checkout points at `--force`. When a failure carries no decoded remedy, run `slipfork doctor`; when `slipfork` is not found, install it or use the `binary` object form shown in [Install](#install).
