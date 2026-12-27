# Writing your first Slipfork world, part 7

This tutorial begins where part 6 left off. In this part we let an OpenCode agent change the `notes` API in its own fork, and open a pull request for that change.

We put `notes` on GitHub, install the Slipfork plugin, and write the OpenCode config, `AGENTS.md` and `CODEOWNERS`. Then we watch the agent make a change, and merge it ourselves.

This is the command that starts the agent's change. Step 16 explains it:

```console
$ opencode run --worktree=health 'Add a GET /api/health endpoint that returns {"ok": true}. Commit the change and push it to origin.'
```

## Why an agent gets a fork

An agent that edits your checkout changes the files you are working on. A fork gives the agent its own checkout, its own world and its own copy of the data. The agent's output is a pull request, and you decide when it merges.

```mermaid
flowchart LR
  A["You ask the agent"] --> B["Fork .forks/health with its own world"]
  B --> C["The agent edits, commits and pushes"]
  C --> D["Pull request on GitHub"]
  D --> E["You merge, then drop the fork"]
```

This page is one recipe. Slipfork ships no OpenCode profile and enforces nothing inside OpenCode. You write the configuration, and OpenCode applies it.

## Put notes on GitHub

### 1. Ignore Python caches

Python writes `__pycache__` folders while the API runs, and they do not belong in git. Add this line to `.gitignore`:

```text title=".gitignore"
__pycache__/
```

uv and the SvelteKit tooling write their own ignore files. `slipfork up` already keeps `.slipfork/` and `.forks/` out of git.

### 2. Commit the project

```console
$ cd ~/notes
$ git add .
$ git commit -m "notes"
```

### 3. Check your GitHub login

```console
$ gh auth status
```

```text
github.com
  ✓ Logged in to github.com account you (~/.config/gh/hosts.yml)
  - Active account: true
```

`gh` uses this login to create the repository, and later to open the pull request.

### 4. Create the repository and push

```console
$ gh repo create notes --private --source . --push
```

This creates a private repository named `notes` under your account. It pushes your commit to that repository.

## Install the plugin

### 5. Clone Slipfork and install the plugin

```console
$ cd ~
$ git clone https://github.com/OffworldNexus/slipfork
$ cd slipfork/packages/opencode-slipfork
$ bun install
```

The plugin drives the `slipfork` binary on your `PATH`, so it adds no second CLI. Keep the clone where it is, because the config points at it.

## Write the OpenCode config

### 6. Point OpenCode at the plugin

Create `.opencode/opencode.jsonc` in `~/notes` with this file. It loads the plugin and nothing else yet:

```jsonc title=".opencode/opencode.jsonc"
{
  "$schema": "https://opencode.ai/config.json",
  "plugins": ["/absolute/path/to/slipfork/packages/opencode-slipfork"]
}
```

Replace the path with the absolute path of your clone, such as `/home/you/slipfork/packages/opencode-slipfork`. If `slipfork` is not on your `PATH`, use the object form in the [agents page](../agents-and-opencode.md#install).

Run this in `~/notes` to check that OpenCode loads the plugin:

```console
$ opencode plugin list
```

The list shows a row named `slipfork`, and it may show other rows too. Right after the server starts, `No plugins found` can appear. Run the command again.

The plugin adds five tools to every session: `slipfork_exec`, `slipfork_logs`, `slipfork_status`, `slipfork_up` and `slipfork_restart`. The [agents page](../agents-and-opencode.md#agent-tools) says what each one does.

### 7. Refuse every shell command first

Put a comma after the plugin line, then add this `permissions` list before the closing brace:

```jsonc title=".opencode/opencode.jsonc"
  "permissions": [
    { "action": "shell", "resource": "*", "effect": "deny" }
  ]
```

OpenCode reads the rules in order, and the last rule that matches decides. This first rule refuses every shell command, and the rules after it open a few again.

You could write `"effect": "ask"` instead of `"deny"`, when you use OpenCode interactively. Then you approve each shell command yourself.

### 8. Allow git and gh

Put a comma after the rule above, then add these two rules inside the list:

```jsonc title=".opencode/opencode.jsonc"
    { "action": "shell", "resource": "git *", "effect": "allow" },
    { "action": "shell", "resource": "gh *", "effect": "allow" }
```

The agent needs `git` to commit and push, and `gh` to open the pull request. You could allow only `git add *`, `git commit *` and `git push *` instead.

With that narrower list, the agent runs no other git command, and `git status` is refused too.

### 9. Refuse skills and subagents

Put a comma after the `gh` rule, then add these two rules:

```jsonc title=".opencode/opencode.jsonc"
    { "action": "skill", "resource": "*", "effect": "deny" },
    { "action": "subagent", "resource": "*", "effect": "deny" }
```

Your own skills and subagents bring their own commands, which this recipe does not expect. A commit skill installed for every project can hand the commit to a subagent, and the shell then refuses its command.

Keep both denied. If you trust a skill and want it, add an allow rule for it after these two.

### 10. Refuse edits to the rule files

Put a comma after the `subagent` rule, then add these four rules last:

```jsonc title=".opencode/opencode.jsonc"
    { "action": "edit", "resource": ".opencode/**", "effect": "deny" },
    { "action": "edit", "resource": "opencode.json", "effect": "deny" },
    { "action": "edit", "resource": "opencode.jsonc", "effect": "deny" },
    { "action": "edit", "resource": "AGENTS.md", "effect": "deny" }
```

The agent's file tools cannot change the OpenCode config or `AGENTS.md`: these rules refuse edits to `.opencode/`, `opencode.json`, `opencode.jsonc` and `AGENTS.md`. Every other edit in the project still needs no prompt.

You could write `"effect": "ask"` instead of `"deny"`, when you use OpenCode interactively. Then you approve each such change yourself.

### 11. Check the whole file

Your `.opencode/opencode.jsonc` should now read:

```jsonc title=".opencode/opencode.jsonc"
{
  "$schema": "https://opencode.ai/config.json",
  "plugins": ["/absolute/path/to/slipfork/packages/opencode-slipfork"],
  "permissions": [
    { "action": "shell", "resource": "*", "effect": "deny" },
    { "action": "shell", "resource": "git *", "effect": "allow" },
    { "action": "shell", "resource": "gh *", "effect": "allow" },
    { "action": "skill", "resource": "*", "effect": "deny" },
    { "action": "subagent", "resource": "*", "effect": "deny" },
    { "action": "edit", "resource": ".opencode/**", "effect": "deny" },
    { "action": "edit", "resource": "opencode.json", "effect": "deny" },
    { "action": "edit", "resource": "opencode.jsonc", "effect": "deny" },
    { "action": "edit", "resource": "AGENTS.md", "effect": "deny" }
  ]
}
```

OpenCode's [permissions reference](https://opencode.ai/docs/permissions) explains every action and how a resource matches.

## Tell the agent how to work

### 12. Write AGENTS.md

OpenCode reads `AGENTS.md` in the project root as the agent's instructions. A small model often puts `cd` or `ls` in front of a git command, and the shell then refuses the whole call.

A call made only of `git` or `gh` commands is allowed, but a call with any other part is refused. So this file asks for one git or gh command per call.

Create `AGENTS.md` in the project root with this text:

```markdown title="AGENTS.md"
# Working in this project

In the shell, run one `git` or `gh` command per call, with no `cd`, `&&` or pipes: anything else is refused. Read files with your file tools and run the project's commands with `slipfork_exec`.
```

### 13. Protect the owners' files

Create `.github/CODEOWNERS`, and replace `@you` with your GitHub user name:

```text title=".github/CODEOWNERS"
/.github/ @you
/.opencode/ @you
/AGENTS.md @you
```

GitHub reads this file from `.github/` before the root, so it goes there. Code that runs in the fork's world cannot write these files, unless the fork's maker names the owner with `--as`.

Commit the three files, and push them:

```console
$ git add .opencode/opencode.jsonc AGENTS.md .github/CODEOWNERS
$ git commit -m "Let an agent work in a fork"
$ git push
```

## Check the rules

Part 6 left the world running. If it is not, run `slipfork up` first.

### 14. Ask for a command the rules refuse

```console
$ opencode run 'Run `ls -la` in the shell and show me what it prints.'
```

`ls` is not on the list, so the shell refuses it. The agent does not retry, and it lists the folder with its file reader instead. Its reply:

```text
The shell call was denied, so I won't retry it. I'll list the directory with the file-reading tool instead, which gives the entries but not `ls -la`'s permissions, owners, or sizes.
```

### 15. Ask the agent to use the world

```console
$ opencode run 'Check that the API works: call the /api/db route from inside the world and tell me what it answers.'
```

The agent uses `slipfork_status`, then `slipfork_exec` inside the `web` service, and answers. Its reply, shortened:

```text
The API works. I called `/api/db` from inside the `web` service, and it answered `200 OK` with `application/json`:

{"version":"PostgreSQL 18.7 (Debian 18.7-1.pgdg13+5) on x86_64-pc-linux-gnu, ..."}
```

## Make a change in a fork

### 16. Ask for the feature in a fork

Run this in `~/notes`:

```console
$ opencode run --worktree=health 'Add a GET /api/health endpoint that returns {"ok": true}. Commit the change and push it to origin.'
```

`--worktree=health` makes a fork named `health`. Its checkout is `.forks/health`, on a branch named `health`, and its world is `health--notes`.

When it works, the agent does these steps in order:

1. It reads the code, then edits `api/app.py`.
2. It restarts `web` with `slipfork_restart`, so the API loads the change.
3. It sends a request inside the world with `slipfork_exec`.
4. It runs `git add api/app.py`, then `git commit`, then `git push origin health`.

!!! warning "The agent stopped before it committed?"

    The agent's first command can chain `ls` or `cat` onto its git commands. The shell refuses the whole call, and a small model may stop there.

    Start a new session in the fork, with no `--continue`:

    ```console
    $ cd .forks/health
    $ opencode run 'Commit the change and push it, one git command at a time.'
    ```

### 17. Open the fork's URL

The fork answers at its own URL:

```console
$ curl -s http://health--notes.localhost/api/health
```

```text
{"ok":true}
```

The parent does not have the route, because the change lives in the fork's checkout:

```console
$ curl -s http://notes.localhost/api/health
```

```text
{"detail":"Not Found"}
```

### 18. Check which files the fork may change

Ask which files the fork may change. Run these on the host, in the fork's folder:

```console
$ cd .forks/health
$ slipfork owners .opencode/opencode.jsonc AGENTS.md .github/CODEOWNERS api/app.py
```

```text
✗ .opencode/opencode.jsonc  owned by @you  refused
✗ AGENTS.md                 owned by @you  refused
✗ .github/CODEOWNERS        owned by @you  refused
✓ api/app.py                no owner
error: this fork may not change 3 paths
next: stop here; only the person who made this fork can allow it, by running `slipfork fork <new-name> --as @you` themselves
```

The change to `api/app.py` is allowed, because that file has no owner. The three rule files are refused, and only the person who made the fork can allow them, with the `--as` form the output names.

`slipfork owners` is a check you run yourself. No git command runs it for you.

## Open a pull request

### 19. Ask the agent to open it

Still in `.forks/health`, run:

```console
$ opencode run 'Open a pull request for this branch with gh pr create --fill.'
```

`gh pr create --fill` prints the pull request's URL:

```text
https://github.com/you/notes/pull/1
```

### 20. Merge, then drop the fork

Read the diff on GitHub, and merge it there. Then pull the merge into `~/notes`, and drop the fork:

```console
$ cd ~/notes
$ git pull
$ slipfork drop health
```

```text
✓ [1/2] stop    health  done  pods stopped  207ms
✓ [2/2] delete  health  done  project + world data  86ms
✓ Dropped health (339ms)
```

The drop needs no `-f`, because the fork's commit is on GitHub. `slipfork drop` keeps a fork whose commits exist nowhere else.

The parent's API reloads on its own, as [part 5](part-5.md) showed. It needs no restart.

## What this does not protect

!!! warning "Limits you accept"

    * Permission rules match command text and are not a security boundary.
    * The world has internet access.
    * `git push` and `gh` act with your login.

    Protect the `main` branch on GitHub, so that a change reaches it only through a pull request you approve. GitHub offers this on private repositories with a paid plan.

## What's next?

You have one recipe that lets an agent work in a fork and open a pull request. For every setting OpenCode offers, read the [Agents & OpenCode](../agents-and-opencode.md) reference.

For every verb, read the [CLI reference](../cli.md).
