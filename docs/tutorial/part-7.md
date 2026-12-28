# Writing your first Slipfork world, part 7

This tutorial begins where part 6 left off. In this part we put two AI agents to work on `notes` at the same time, without letting either of them near the app you are running.

## Why give an agent its own world?

An agent is most useful when you let it get on with the job: change the code, run it, try things, fix what broke. In your own checkout, that means it can also break the app you are using or leave junk in your database.

Two agents make it worse. They overwrite each other's files, restart each other's server and share one set of data.

A fork solves both. Each agent gets the whole project to itself: its own copy of the code, its own running app, its own copy of the database and its own URL. It can experiment freely, and you decide afterwards what comes back.

```mermaid
flowchart LR
  you["notes<br/>your app and data<br/>notes.localhost"]
  you -->|fork| a["Agent 1: save notes<br/>code, app and data<br/>notes-api--notes.localhost"]
  you -->|fork| b["Agent 2: change the page<br/>code, app and data<br/>tagline--notes.localhost"]
  a -->|pull request| gh["GitHub<br/>you review and merge"]
  b -->|pull request| gh
  gh -->|git pull| you
```

Here is what we will do:

1. Put `notes` on GitHub, so the agents' work comes back as pull requests.
2. Teach OpenCode about Slipfork, with one plugin.
3. Start two agents side by side and try their work before accepting it.

## What you need

| Tool | What it is, and why we need it | Get it |
| :--- | :--- | :--- |
| OpenCode | The coding agent we drive in this part. Connect it to a model with `/connect`. | [OpenCode docs](https://opencode.ai/docs/) |
| A GitHub account | Where the agents push their branches and where you review them. | [github.com](https://github.com/signup) |
| `gh` | GitHub's command line tool. We use it to create the repository, and the agents use it to open pull requests. | [cli.github.com](https://cli.github.com/), or `sudo apt install gh` on Debian or Ubuntu |

Sign `gh` in to your account. It asks a few questions and opens your browser:

```console
$ gh auth login
```

`gh auth status` then shows `Logged in to github.com` with your account name.

## Put notes on GitHub

An agent should not write into your project directly. It commits on its own branch, pushes it and asks you to merge it, which is a pull request. For that, `notes` needs a first commit and a home on GitHub.

### 1. Make the first commit

Git records every file you do not tell it to ignore. Running the API leaves Python's `__pycache__/` folders behind, which are not source code, so create `.gitignore` in `~/notes`:

```text title=".gitignore"
__pycache__/
```

The other generated folders, such as `.venv` and `node_modules`, are already ignored by the tools that made them. Commit the project:

```console
$ cd ~/notes
$ git add .
$ git commit -m "notes: API, database and front"
$ git branch -M main
```

### 2. Create the repository

This creates a private repository called `notes` on your account, and pushes your commit to it:

```console
$ gh repo create notes --private --source . --push
```

`--source .` says that the repository is the folder you are in, and `--push` uploads it right away.

## Teach OpenCode about Slipfork

Out of the box, OpenCode knows nothing about worlds: it would edit a copy of your files and run them on your machine. The Slipfork plugin changes two things:

* **A new worktree is a fork.** When you ask OpenCode for one, you get a checkout with its own running app and data.
* **The agent can work inside that world.** It gets tools to run tests and commands there, read its logs and restart its services.

### 3. Add the plugin

Create `.opencode/opencode.jsonc` in `~/notes`:

```jsonc title=".opencode/opencode.jsonc"
{
  "$schema": "https://opencode.ai/config.json",
  "plugins": ["@offworldnexus/opencode-slipfork"],
  "permissions": [
    { "action": "shell", "resource": "*", "effect": "ask" },
    { "action": "edit", "resource": ".opencode/**", "effect": "ask" },
    { "action": "edit", "resource": "opencode.json*", "effect": "ask" }
  ]
}
```

`plugins` is the whole installation: OpenCode downloads the plugin from npm by itself.

`permissions` decides what the agent may do on **your** machine without asking. It can edit the project's files freely, but every shell command, and every change to these rules, waits for your yes.

### 4. Check it and commit it

```console
$ opencode plugin list
```

The list has a row named `slipfork`. If it says `No plugins found`, the plugin is still downloading, so run the command again.

Commit the file, so every fork starts with the same setup:

```console
$ git add .opencode/opencode.jsonc
$ git commit -m "Let agents work in forks"
$ git push
```

## Start two agents

Your world from part 6 should still be running. If it is not, run `slipfork up`.

### 5. Give the first agent a feature

`notes` cannot save a note yet. Open OpenCode in your project:

```console
$ cd ~/notes
$ opencode
```

Type `/worktrees`, press Enter, then Ctrl+A. Name the worktree `notes-api` and press Enter.

A new session opens, marked `(new worktree)`. Ask for the feature:

> Let people save notes in PostgreSQL. POST /api/notes takes {"text": "..."} and GET /api/notes returns the saved texts as a JSON list. Create the table at startup if it is missing. Try it in the world, then commit and push.

Sending that request is what creates the fork. Slipfork copies your code and your database, boots them as a second world, and the path at the bottom now ends in `.forks/notes-api`.

### 6. Give the second agent another one

Do not wait for the first agent. Open a second terminal:

```console
$ cd ~/notes
$ opencode
```

Make another worktree the same way, call it `tagline`, and ask:

> Under the heading on the front page, add the line: Notes that fork with your code. Commit and push.

Both agents now work at once, each in its own files, app and database.

### Answering the agents

The agent's work inside its world raises no question: that world is a copy, made to be experimented on. When it wants to run a command on your machine, such as `git commit`, OpenCode shows it to you first.

Choose `Allow once` if the command only reads files, or commits and pushes the agent's own change. Otherwise choose `Reject`, and say what you want instead.

## Try the work before you accept it

When an agent says it is done, you do not have to take its word for it. Its app is running, so use it.

### 7. Open both forks

Save a note in the first fork, then list its notes:

```console
$ curl -s -X POST http://notes-api--notes.localhost/api/notes -H 'content-type: application/json' -d '{"text": "only in the fork"}'
$ curl -s http://notes-api--notes.localhost/api/notes
```

Your note is in the list, next to anything the agent saved while trying its work. Now ask your own app:

```console
$ curl -s http://notes.localhost/api/notes
```

```text
{"detail":"Not Found"}
```

Your app has never heard of notes: the new code and the new table exist only in the fork.

Then open <http://tagline--notes.localhost> in your browser to see the second agent's line, and compare it with <http://notes.localhost>.

## Bring it home

### 8. Open the pull requests

In each OpenCode session, ask:

> Open a pull request for this branch with gh pr create --fill.

Allow the command. It prints the address of the pull request.

### 9. Merge them

Read each diff on GitHub, as you would a colleague's, and merge the ones you like. Then fetch the result:

```console
$ cd ~/notes
$ git pull
```

Your app reloads with both changes. Its list of notes is empty, because the notes you saved belong to the fork.

### 10. Throw the forks away

Quit the second OpenCode. In the first one, type `/worktrees`, select a fork and press Ctrl+D twice. Do the same for the other one.

That removes the checkout, its app and its data. If a fork holds changes that are not saved anywhere else, OpenCode refuses and tells you what to do.

## What a fork does not protect

!!! warning "Know the limits"

    * The permission rules match the text of commands. They are not a security boundary: you are the check on every prompt.
    * A world can reach the internet.
    * `git push` and `gh` act with your GitHub login.

    Protect your `main` branch on GitHub, so that nothing reaches it without a pull request. On a private repository, this needs a paid GitHub plan.

## What's next?

That is the end of the tutorial: from an empty folder to two agents working on your app, each in a copy of it that you can throw away.

[Agents & OpenCode](../agents-and-opencode.md) goes further into forks, the agents' tools and what to do when something is refused. The [Forkfile reference](../forkfile.md) covers everything a world can contain.
