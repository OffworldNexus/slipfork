# Writing your first Slipfork world, part 7

In this part, an OpenCode agent changes the `notes` API in its own fork, and you merge the change on GitHub. A worktree made in OpenCode is a fork, with its own checkout, world and data. The session in that worktree works on the fork, and a session in `~/notes` works on the main world. The [big picture](../agents-and-opencode.md#the-big-picture) explains how this works.

Checked with OpenCode 2.6.7.

```mermaid
flowchart LR
  A["Make a worktree in OpenCode: .forks/health"] --> B["The agent edits, commits and pushes in the fork"]
  B --> C["Pull request on GitHub"]
  C --> D["You merge, then remove the fork"]
```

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

## Write the config and owners

### 6. Write the config

Create `.opencode/opencode.jsonc` in `~/notes` with this file. Replace the path with the absolute path of your clone, such as `/home/you/slipfork/packages/opencode-slipfork`.

```jsonc title=".opencode/opencode.jsonc"
{
  "$schema": "https://opencode.ai/config.json",
  "plugins": ["/absolute/path/to/slipfork/packages/opencode-slipfork"],
  "permissions": [
    {"action": "shell", "resource": "*", "effect": "ask"},
    {"action": "edit", "resource": ".opencode/**", "effect": "ask"},
    {"action": "edit", "resource": "opencode.json*", "effect": "ask"}
  ]
}
```

The `plugins` line loads the Slipfork plugin. The three rules make OpenCode ask you first:

| Rule | What it does |
| :--- | :--- |
| `shell` `*` `ask` | Every shell command waits for your answer. |
| `edit` `.opencode/**` `ask` | An edit to the OpenCode config folder waits for your answer. |
| `edit` `opencode.json*` `ask` | An edit to `opencode.json` or `opencode.jsonc` waits for your answer. |

Edits to other files need no prompt. If `slipfork` is not on your `PATH`, use the object form in the [agents page](../agents-and-opencode.md#install).

Check that OpenCode loads the plugin. Run this in `~/notes`:

```console
$ opencode plugin list
```

The list shows a row named `slipfork`. Right after the server starts, `No plugins found` can appear. Run the command again.

The plugin adds five tools: `slipfork_exec`, `slipfork_logs`, `slipfork_status`, `slipfork_up` and `slipfork_restart`. The [agents page](../agents-and-opencode.md#agent-tools) says what each one does.

### 7. Protect the owners' files

Create `.github/CODEOWNERS`, and replace `@you` with your GitHub user name:

```text title=".github/CODEOWNERS"
/.github/ @you
/.opencode/ @you
```

GitHub reads this file from `.github/` before the root, so it goes there. Code that runs in the fork's world cannot write these files, unless the fork's maker names the owner with `--as`.

Commit the two files, and push them:

```console
$ git add .opencode/opencode.jsonc .github/CODEOWNERS
$ git commit -m "Let an agent work in a fork"
$ git push
```

## How to answer a prompt

OpenCode stops at each prompt, and it shows the whole command. A command is often several commands joined together, so read every part. A read stops being a read when it redirects into a file with `>` or `>>` (`2>&1` and `2>/dev/null` are fine), passes `--output`, or runs `find` with `-exec`, `-delete`, `-fprint`, `-fprint0` or `-fls`. Then choose:

* `Allow once` when every part only reads, such as `ls`, `cat`, `head`, `echo`, `find`, `git status`, `git diff`, `git log`, `git ls-files`, `git remote -v`, or `cd` into your project; or is a `git add`, `git commit` or `git push` of your own change. Also choose it for `gh pr create` when you asked for the pull request.
* `Reject` when any part writes a file (other than your `git add` and `git commit`), runs the project's code or a script, reaches the network (other than `git push` and `gh pr create`), or changes git's configuration.
* Do not choose `Always allow`. It saves a rule for the project.

`Reject` stops the agent. Type what you want instead. For the project's own commands, type "use slipfork_exec".

## Check the rules

Part 6 left the world running. If it is not, run `slipfork up` first.

Start the OpenCode interface in `~/notes`:

```console
$ cd ~/notes
$ opencode
```

Type each request, then press Enter.

### 8. Ask for a command that needs a prompt

Type this request:

> Run `ls -la` in the shell and show me what it prints.

A **Permission required** prompt shows `$ ls -la`. Choose `Reject`. The agent stops.

### 9. Ask the agent to use the world

Type this request:

> Check that the API works: call the /api/db route from inside the world and tell me what it answers.

The `slipfork_*` tools raise no prompt, so the agent answers without asking you.

## Make a change in a fork

### 10. Create the fork

In `~/notes`, type `/worktrees` and press Enter. Press Ctrl+A, name the worktree `health`, and press Enter.

A new session opens in the fork. The path at the bottom ends in `.forks/health:health`.

If creating the worktree shows "no world is running in this project", run `slipfork up` in a terminal, then create it again.

### 11. Ask for the feature

In the new session, type this request:

> Add a GET /api/health endpoint that returns {"ok": true}. Commit the change and push it to origin.

In a real run, the agent asked three times, and each prompt was one joined command: reading the files, committing, and pushing. The wording and the number of prompts vary between runs. Answer each one as described in [How to answer a prompt](#how-to-answer-a-prompt).

### 12. Open the fork's URL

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

### 13. Check which files the fork may change

Ask which files the fork may change. Run these in a terminal, in the fork's folder:

```console
$ cd .forks/health
$ slipfork owners .opencode/opencode.jsonc .github/CODEOWNERS api/app.py
```

```text
✗ .opencode/opencode.jsonc  owned by @you  refused
✗ .github/CODEOWNERS        owned by @you  refused
✓ api/app.py                no owner
error: this fork may not change 2 paths
next: stop here; only the person who made this fork can allow it, by running `slipfork fork <new-name> --as @you` themselves
```

The change to `api/app.py` is allowed, because that file has no owner. The two rule files are refused, and only the person who made the fork can allow them, with the `--as` form the output names.

`slipfork owners` is a check you run yourself. No git command runs it for you.

## Open a pull request

### 14. Ask the agent to open it

In the same session, type this request:

> Open a pull request for this branch with gh pr create --fill.

Choose `Allow once` for the `gh pr create` command. The command prints the pull request's URL, such as:

```text
https://github.com/you/notes/pull/1
```

### 15. Merge, then remove the fork

Read the diff on GitHub, and merge the pull request there. Then pull the merge into `~/notes`:

```console
$ cd ~/notes
$ git pull
```

Remove the fork in OpenCode. Type `/worktrees` and press Enter, select `.forks/health`, and press Ctrl+D twice. OpenCode refuses a fork with uncommitted changes, and it shows the reason and a `next:` line. Removing the worktree you are in takes you back to `~/notes`.

Instead of OpenCode, you can remove the fork in a terminal with `slipfork drop health`:

```console
$ slipfork drop health
```

The fork's commit is on GitHub, so neither removal needs force.

## What this does not protect

!!! warning "Limits you accept"

    * Permission rules match command text, so they are not a security boundary. You are the check on every prompt.
    * The world has internet access.
    * `git push` and `gh` act with your login.

    Protect the `main` branch on GitHub, so that a change reaches it only through a pull request you approve. GitHub offers this on private repositories with a paid plan.

## What's next?

You have one recipe that lets an agent work in a fork and open a pull request. For every setting OpenCode offers, read the [Agents & OpenCode](../agents-and-opencode.md) reference.

For every verb, read the [CLI reference](../cli.md).
