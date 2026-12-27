# Agent tools: five `slipfork_*` tools in each session

The `@slipfork/opencode` plugin gives every OpenCode session five tools, and each one acts on that session's own fork. The plugin adds these tools and its worktree and shell hooks. It does not configure, restrict or remove anything else in OpenCode.

## 1. Where a call runs

```mermaid
flowchart LR
  S["OpenCode session"] --> T["slipfork_* tool"]
  T -->|"cwd = the session's folder"| C["slipfork CLI"]
  C --> W["the world: Forkfile services"]
```

The tool reads the session's folder from OpenCode, and the CLI picks the world from that folder. No tool input names a project, fork or world.

## 2. The tools

| Tool | Input | Does |
| :--- | :--- | :--- |
| `slipfork_exec` | `command` (at most 4,000 characters), `service` (optional) | Runs one command with `sh -c` in the world, or in one service |
| `slipfork_logs` | `service`, `tail` (1 to 500, default 100) | Shows the last lines of one service's log |
| `slipfork_status` | none | Shows the world's name, URL and path |
| `slipfork_up` | none | Boots or reconciles the world from its Forkfile |
| `slipfork_restart` | `service` (optional) | Restarts one service, or every service when none is named |

`service` takes an id the Forkfile declares when the plugin loads it. Without a readable Forkfile it takes any id of the form `[a-z0-9][a-z0-9_-]{0,62}`.

## 3. Input checks

Each tool checks its own input before it runs anything.

- A key the tool does not take is refused. A key that would name a project, fork, world, directory, working directory, path, worktree or URL is refused by name.
- A refusal is one line plus `next:`, which repeats the call to make.
- `slipfork_exec` output is bounded. The first and last 16,384 characters of each stream are kept, and the count of characters left out is stated.

## 4. Sessions without a running world

| Session folder | Result |
| :--- | :--- |
| The project folder | The tools act on the main world, named `project`. With no running world, each tool gives the same step as a fork. |
| A fork checkout with a running world | The tools act on that fork's world. |
| A fork checkout with no running world | Each tool keeps the CLI's own output and adds `next: call slipfork_up with {}`. `slipfork_status` reads `fork <name> has no running world` and gives the same step. |
| Any other folder, or an unknown session | No command runs. The answer names the one step: start a session in the project folder or in its fork. |

## 5. Context and environment

A session whose folder is a fork checkout gets one context line that names its world and URL. In that checkout the shell hook adds `SLIPFORK_WORLD` and `SLIPFORK_URL` to each shell command. The hook does not change the command.

## 6. Forks

When OpenCode creates a worktree, the plugin forks the project with the `slipfork` CLI. At unload it drops the forks it created, and it never forces a drop. When OpenCode removes a worktree, the drop passes on OpenCode's own `force` flag and no other.

## 7. Limits

- The tools run the `slipfork` CLI, which applies its own rules. In a fork, a service cannot write `.git`, and files a `CODEOWNERS` owner holds are read-only there (`03` §7.7).
- Cancelling a call stops the `slipfork` client, and `exec` then stops the command and its processes (#366). A process that had already detached from the command may survive.
