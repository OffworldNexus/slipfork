# Agent tools: five `slipfork_*` tools in each session

The `@offworldnexus/opencode-slipfork` plugin gives every OpenCode session five tools. Each one acts on that session's world: its fork, or the project's main world when the session is in the project folder. The plugin adds these tools and its worktree and shell hooks. It does not configure, restrict or remove anything else in OpenCode.

The tools are written for a user-level agent, including a small model. Each result says where the call ran, what state the service is in when the tool knows it, and the one call to make next. The CLI is the source of truth: the plugin reads the CLI's `--json` status and never parses a Dockerfile or a Forkfile itself.

## 1. Where a call runs

```mermaid
flowchart LR
  S["OpenCode session"] --> T["slipfork_* tool"]
  T -->|"cwd = the session's folder"| C["slipfork CLI"]
  C --> W["the world: Forkfile services"]
  T -->|"status --json, bounded to 10 s"| C
```

Tests, installs, package managers and scripts of the project run in the world, not in the host shell. A command starts in its service's own folder of the checkout (the image's WORKDIR is mounted there). Relative paths apply only inside that command, and the command does not `cd` into the folder. The agent's file tools see the whole checkout, so their paths carry the folder's name (never the checkout root alone).

There is no second path for the checkout inside the world. An install through a second path (a mount at the host checkout path) records that path in the environment, for example a virtualenv or a shim, and a fork does not have that path, so the copy breaks. The world has one path per service folder: its WORKDIR. The tools answer a host path with the relative path instead.

## 2. The tools

| Tool | Input | Does |
| :--- | :--- | :--- |
| `slipfork_exec` | `command` (at most 4,000 characters), `service` | Runs one command with `sh -c` in the service's folder. Not for git: git works on the checkout itself, so commit and push with the agent's shell tool |
| `slipfork_logs` | `service` | Shows the last 100 lines of one service's log |
| `slipfork_status` | none | Shows the session's world: its URL, its host path, and each service's state and folder |
| `slipfork_up` | none | Boots or reconciles the world from its Forkfile, which applies a Forkfile or Dockerfile change; its result lists each service's state |
| `slipfork_restart` | `service` | Restarts one service, so it loads edited code; without `service`, every service restarts |

The `service` input follows the Forkfile:

- **Exactly one service:** `service` is optional on `slipfork_exec`, `slipfork_logs` and `slipfork_restart`, and it defaults to that service. The plugin always names the service to the CLI, which cannot pick one from the project root. A different id is refused, and the refusal names the real id.
- **Several services:** `slipfork_exec` and `slipfork_logs` require `service`; `slipfork_restart` keeps it optional, and without it every service restarts. The schema does not list the ids (the description names them): each call checks its id against the Forkfile as it is at the call, so a service added after the tools loaded is accepted. An exec without `service` runs nothing and answers with the call that names the service the session's folder is in, or with `slipfork_status with {}` when no service folder holds it. A folder name is not a service id, and is refused with the real ids.
- **No readable Forkfile:** `service` takes any id of the form `[a-z0-9][a-z0-9_-]{0,62}`.

Only the world's services count. Databases, caches and images that the status lists beside them are not services and never appear in a result.

No tool takes a project, fork, world, directory, working directory, path, worktree or URL. Each tool checks its own input before it runs anything. A refusal is one line plus one `next:` call with the agent's own input filled in.

## 3. The result

A result has these parts, top to bottom:

1. **The body:** the CLI's stdout, then `--- stderr ---` and the stderr. For `slipfork_logs` it is the last 100 lines of stdout. The body is bounded: the first and last 16,384 characters of each stream are kept, and the count of characters left out is stated.
2. **The notes:** one line each for an unknown service state, owner lines the pin cap did not pin, a WORKDIR path in the output, a host path in the command, a failed `cd` (section 5), or, from the project folder, a fork or a git worktree that is not this world (section 8).
3. **The stale lines:** one line per running service that started before the last edit, or one line when the Forkfile or a Dockerfile changed since the last `up` (section 4).
4. **The facts line:** it always starts with `exit <code>`. It names the service, its state, its URL and `ran in <folder>` only when the call knows them. A call knows them when it names a service, when the Forkfile has one service, or when the session's folder is inside a service's folder. `slipfork_up` and `slipfork_restart` also list each service's state in the facts line. `url` appears only when the service has a route. A call the CLI refused before anything ran (its own `error:` line and a `next:` line on stderr) never says `ran in`.
5. **At most one `next:` line:** the exact call to make, with its arguments filled in.

The `next:` rule:

- A tool adds at most one `next:` line.
- A `next:` line the CLI printed on stderr for a failure stands in for the tool's, and the tool adds none. An owner line's own `next:` (section 6) always stands.
- Slipfork's own no-world error is not a command's output: its shell `next:` line is replaced by `next: call slipfork_up with {}`.
- The tool never rewrites a command or its output. It only adds lines.

## 4. Stale services

`slipfork status --json` reports, for each service of the world, two facts (`specs/02` §3):

- `changed_since_start`: the newest code file under the service's folder changed since it started, or `null`. It is always `null` for a service whose run command reloads on its own (`--reload`, `--watch`, `vite`, `next dev`, `nodemon`, `cargo watch`), because that server already picked the edit up.
- `config_changed_since_up`: the newest `Forkfile` or `Dockerfile` under the service's folder changed since the last successful `up`, or `null`.

The tools do not compute these facts again. They render them:

| Fact | Line | Call the line names |
| :--- | :--- | :--- |
| `changed_since_start` on a running service | `<service> started before your last edit (<file>); call slipfork_restart with {}` | `{}` with one service, `{"service":"<id>"}` with several |
| `config_changed_since_up` | `the Forkfile or a Dockerfile changed since your last up (<file>); call slipfork_up with {}` | `slipfork_up with {}` |

Every stale line names its call, even when a wrong-path hint or a CLI `next:` takes the one `next:` line. The one `next:` line is the first stale call only when nothing else takes it.

`slipfork_exec`, `slipfork_logs`, `slipfork_status`, `slipfork_up` and `slipfork_restart` all carry these lines.

## 5. Wrong paths

- **A `cd` into the service's own folder.** When the command begins with `cd <target> && …` and the shell reports that the `cd` failed, the note says the command already starts there. If the target resolves to the service's own folder, the next call is the same command without the `cd`. Any other target is a note only: no call is offered.
- **A host path in the command.** The world has no host paths. The note names the service whose folder holds the path, and the next call repeats the command with the path made relative to that folder (inside the command only; the file tools keep the whole checkout) (and with `service` when there are several). When no service folder holds the path, the note says the file is not visible to any service, and the next call is `slipfork_status with {}`.
- **A git command with no git in the service.** When an exec of `git …` (after any leading `cd` into the service's folder) fails with exit 127 and `git: not found`, the note says git is not in the world and works on the checkout itself. The one `next:` names the agent's shell tool with the same git command, without the leading `cd`. When the rest is not a clean git command, the call names the shell tool alone.
- **A WORKDIR path in the output.** A traceback that shows `/project/app.py` is the checkout's `api/` folder. The note says which checkout folder it is. The output is not rewritten.
- **A fork folder in the command, from the project folder.** The command names `<project>/.forks/<name>`, or a relative `.forks/<name>`. When the status read lists that fork, the note says the fork has its own world, and the one call is `tools.opencode.session.move` with the fork's folder from the status. When the status does not list it, there is no note and no call. Either way the path gets no relative rewrite and no "not visible" hint.
- **A git worktree with no world in the command.** The command names a worktree that section 8 lists. The path gets no rewrite and no call.

The analysis lives in `wrong-path.ts`, so the rules are in one place.

## 6. Owner lines

`slipfork` prints owner lines when a command or a setup step writes an owned path that a fork does not hold (`slipfork owners`, `specs/03` §7.7). Two forms are recognised, because they are the prefixes the CLI prints:

- `this fork may not change <path>: <reason>`, or `this fork may not change <n> paths`;
- `<path> belongs to <owners>, and this fork does not have that identity`.

The `next:` line the CLI prints under such a line is kept with it. Owner lines and their `next:` lines are pinned while the output streams, so the output bound never drops them. A line the bound kept is not printed twice. When more owner lines arrive than the pin holds (40 lines), the note says how many were not pinned. An owner line's own `next:` is the one `next:` line, so the tool adds none. A stale line still names its restart call.

## 7. Errors

Every error is one line of what happened, then one `next:` call with its arguments filled in: the agent's own command, and a real service id. A refusal for an input the tool does not take repeats the call without that input. An exec with several services and no `service` runs nothing and answers with the call that names one (section 2). A near-miss service id gets the call with the closest id. A service id with no near match gets `slipfork_status with {}`, which lists the ids. A folder name is refused the same way, with the real ids. The CLI's own `next:` is kept, except the no-world case (section 3).

## 8. Sessions without a running world

| Session | Result |
| :--- | :--- |
| The project folder | The tools act on the project's main world. |
| A fork checkout | The tools act on that fork's world. |
| Its world is not running | The CLI's own error is kept, the shell `next:` line is replaced, and the result ends with `exit <code>` and `next: call slipfork_up with {}`. `slipfork_status` reads `this session's world (<which>) is not running. next: call slipfork_up with {}`. |
| A git worktree that is not a fork | No command runs. The answer names the folder, says that a folder made with `git worktree add` has no world, and gives the steps: `tools.opencode.worktree_create` with `{"name":"<new-name>"}`, then `tools.opencode.session.move` with the directory it returns. Files changed in the worktree are not carried over. |
| Any other folder, or an unknown session | No command runs. For an unknown session the answer names the one step: start a session in the project folder or in its fork. |

A call whose own run reported no world does not read the status a second time.

**The main world's other places.** A call from the project folder runs on the main checkout. Its result then says where other work lives, before the facts line, in at most three lines per kind:

- **Forks with their own world.** One line per fork, naming the fork and the `tools.opencode.session.move` call that works there. Past three forks, the lines name two and count the rest. A fork the command names (section 5) is not repeated here. The lines come from the status read of this call; an unknown read gives none.
- **Git worktrees with no world.** One line per worktree that `git worktree add` made since the session began, and that is not a fork. A worktree made before the session is not named, so a person's old worktrees add no noise. Past three, the lines name two and count the rest. The lines show when the status read is unknown.

Neither kind shows when the call ran with no world, since the call did not run.

A status row names its own checkout. A fork is a row with a fork name whose folder is under `<project>/.forks/`. The main row is the one whose folder is the project. The plugin never matches rows by their project field, which every row sets to its own checkout.

A subagent works in its parent's folder, so the same rules hold for it.

Making a worktree does not move the session into it, whether it was made with `git worktree add` or with `tools.opencode.worktree_create`.

## 9. Status

`slipfork_status` lists the session's world: `world <name>`, `url <url>`, `host path <path>, which does not exist in the world`, then one line per service with its state and folder. The host path is labelled because the world has none. Each service line names its URL only when the service has a route. From the project folder, it also names the other forks and worktrees (section 8). Making a worktree does not move the session into it.

## 10. Environment

A fork checkout's shell hook adds `SLIPFORK_WORLD` and `SLIPFORK_URL` to each shell command, and never changes the command. The session gets no context line: the tools' results name the world, and status names each service's state. The plugin adds no session hook.

## 11. Second read

After a call that reports a world, the plugin reads `status --json` once more, bounded to ten seconds. A read that fails, times out, or does not decode gives the one line `service state unknown`: no stale line is claimed and the facts name no service. A call that reported no world makes no second read.

## 12. Forks

Inside a fork, OpenCode gives the plugin the fork's folder as the session's project. The plugin takes the project as the folder above every trailing `.forks/<name>`, so the project is the same from the main folder and from any fork. Its Forkfile is still the one in the folder OpenCode gave. A shell command in a fork the plugin did not create (it was loaded there, or the fork was made elsewhere) makes the plugin read the CLI's fork list once, to find that fork's world.

When OpenCode creates a worktree, the plugin forks the project with the `slipfork` CLI. `tools.opencode.worktree_create` forks the project folder, not the session's current fork, so a worktree made from a fork is a fork of the project too. When no world runs in the project, the fork is refused, and the error's `next:` names the step that starts it: `slipfork_up` with `{}`, or `slipfork up` in the project root, then create the worktree again.

Nothing drops a fork at unload: restarting OpenCode, saving its config or updating the plugin leaves every fork in place. A fork goes only when OpenCode removes its worktree, or when the user runs `slipfork drop`. When OpenCode removes a worktree, the drop passes on OpenCode's own `force` flag and no other. `slipfork status` lists the forks that remain.

A worktree made with `git worktree add` has no world. The plugin does not block git: it names such a worktree in the results of section 8.

The `slipfork_exec` and `slipfork_status` descriptions say how an agent works in a worktree of its own: make it with `tools.opencode.worktree_create`, then move the session into the directory it returns before it edits or runs anything.

## 13. Limits

- The tools run the `slipfork` CLI, which applies its own rules. In a fork, a service cannot write `.git`, and files a `CODEOWNERS` owner holds are read-only there (`03` §7.7).
- Cancelling a call stops the `slipfork` client, and `exec` then stops the command and its processes (#366). A process that had already detached from the command may survive.
- The stale facts are as current as the last `status --json`. A result reflects the state at its end, read after the call runs.
