# Agents & OpenCode

The goal: hand several jobs to several coding agents at once, and let them work without supervising every step, while your own app and data stay as they are.

An agent in your checkout can break what you are running, and two agents in one checkout break each other. With the Slipfork plugin for [OpenCode](https://opencode.ai/), each agent works in a **fork** instead: its own code, its own running app, its own copy of the database, at its own URL.

New to this? [Part 7 of the tutorial](tutorial/part-7.md) walks through it with two agents. This page is what you come back to.

## The big picture

```mermaid
flowchart LR
  subgraph yours["Your project: acme-shop"]
    main["Your world<br/>acme-shop.localhost"]
  end
  subgraph forks["One fork per job"]
    billing["billing-api<br/>code, app and data<br/>billing-api--acme-shop.localhost"]
    search["search<br/>code, app and data<br/>search--acme-shop.localhost"]
  end
  main -->|fork| billing
  main -->|fork| search
  s1["Agent 1"] --> billing
  s2["Agent 2"] --> search
  billing -->|pull request| review["You review and merge"]
  search -->|pull request| review
  review -->|git pull| main
```

Three rules explain everything else:

1. **A worktree is a fork.** When OpenCode makes a worktree, Slipfork copies the project and its data, and boots the copy.
2. **A session acts on the folder it is in.** In a fork's folder, the agent's tools act on that fork. In your project folder, they act on your world.
3. **A fork stays until you remove it.** Ending a session or restarting OpenCode removes nothing.

## Set it up

You need [Slipfork](install.md) and OpenCode. Add the plugin to your project:

```jsonc title=".opencode/opencode.jsonc"
{
  "plugins": ["@offworldnexus/opencode-slipfork"]
}
```

OpenCode downloads it from npm. `opencode plugin list` then shows a row named `slipfork`, and `opencode plugin update` brings in a newer release.

Start your project's world once with `slipfork up`. Forks are copies of it.

If OpenCode cannot find the `slipfork` command, give the plugin its path:

```jsonc title=".opencode/opencode.jsonc"
{
  "plugins": [
    {
      "package": "@offworldnexus/opencode-slipfork",
      "options": { "binary": "/absolute/path/to/slipfork" }
    }
  ]
}
```

## Work with forks

| To | In OpenCode | In a terminal |
| :--- | :--- | :--- |
| Start a job in a new fork | `/worktrees`, then Ctrl+A | `opencode run --worktree=<name> '<request>'` |
| See every fork and its URL | `/worktrees` lists the forks | `slipfork status` |
| Try the work | Open the fork's URL | `curl http://<fork>--<world>.localhost` |
| Throw a fork away | `/worktrees`, select it, Ctrl+D twice | `slipfork drop <name>` |

The agent can also make a fork itself, when you ask it to work in a worktree of its own. Its session stays in its old folder until it moves to the new one, and the plugin's tools tell the agent how.

`git worktree add` is not a fork: it makes a folder with no app and no data, and the plugin's tools say so.

## What is isolated, and what is not

| | In a fork |
| :--- | :--- |
| Files | A separate checkout on its own branch |
| Running app | Separate services, at a separate URL |
| Database and bucket | A copy, taken when the fork was made |
| Commands run with the plugin's tools | Run inside the fork's world |
| Shell commands of the agent | Run on **your machine**, subject to OpenCode's [permissions](https://opencode.ai/docs/permissions) |
| Internet | Reachable from the world |
| `git push` and `gh` | Act with your login |

A fork protects your app and your data. It does not confine the agent's shell, so decide what it may run without asking.

Code running in a fork's world cannot write the fork's `.git`. Files that have an owner in `CODEOWNERS` are read-only there too, unless the fork was made with that owner's `--as` identity, which the plugin never passes.

## Removing forks

Slipfork refuses to drop a fork that is the only place some work exists: uncommitted changes, or commits that are neither pushed nor in your project. The refusal says why, and its `next:` line says how to keep the work.

`slipfork drop -f` discards it anyway. The plugin passes `-f` only when OpenCode itself forces a removal.

An agent can remove a fork with OpenCode's `worktree_remove` tool. OpenCode checks its `edit` permission first, which allows without asking by default.

## The agent's tools

| Tool | Does |
| :--- | :--- |
| `slipfork_exec` | Runs one command in a service, such as tests, installs or scripts. It starts in that service's folder. |
| `slipfork_logs` | Shows the last 100 lines of a service's log. |
| `slipfork_status` | Shows the world, and each service's state, URL and folder. |
| `slipfork_up` | Starts the world, or applies a change to the Forkfile or a Dockerfile. |
| `slipfork_restart` | Restarts one service, so it loads edited code, or all of them. |

The tools take no project or path: they act on the world of the session's folder. With several services, `slipfork_exec` and `slipfork_logs` need the service's name.

In a fork, shell commands also get two variables: `SLIPFORK_WORLD`, the fork's world name, and `SLIPFORK_URL`, its address.

## When something is refused

| You see | Do |
| :--- | :--- |
| `no slipfork binary found` | Install Slipfork, or set the `binary` option. |
| A fork with no running world | `slipfork up <name>` |
| `worktree_create` fails | Start your project's world with `slipfork up`, then try again. |
| A failure with no `next:` line | `slipfork doctor` names what is wrong and how to fix it. |

## Where next

* [Under the hood](under-the-hood.md): why a fork takes seconds instead of a full copy.
* [CLI reference](cli.md): `fork`, `drop` and `status` in detail.
* [Troubleshooting](troubleshooting.md): file system, dirty checkout and daemon failures.
