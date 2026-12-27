# Sandboxed agents: one fork, five tools, five ways out

An agent that edits and runs a fork should not reach past it. This spec gives the permission profile, the five tools and the five ways out that epic #361 tracks, with the trial's results and limits. The trial ran its own plugin, since removed from the tree; the shipped plugin is `packages/opencode-slipfork`, outside the `slipfork` binary.

**Excerpt, not a working config.** This is the first rules of the §3 profile, closed so it parses. It does not work alone: without the rest of §3, shell and most tools are denied. Use the full block in §3.

```jsonc
{
  "plugins": [{ "package": "__PLUGIN_PACKAGE__", "options": { "binary": "__SLIPFORK_BINARY__", "sandbox": true } }],
  "permissions": [
    { "action": "*", "resource": "*", "effect": "deny" },
    { "action": "read", "resource": "*", "effect": "allow" },
    { "action": "slipfork_exec", "resource": "*", "effect": "allow" }
  ]
}
```

## 1. Where each step runs

The agent and git run on the host. Files are read and edited in the fork's checkout, and commands run in the world.

```mermaid
flowchart LR
  AG["OpenCode agent, host"] --> PL["sandbox plugin"]
  PL -->|"shell: one plain git command"| GIT["git, host"]
  PL -->|"read, glob, grep, edit, write"| FILES["fork checkout"]
  PL -->|"slipfork_* tools"| WORLD["world: Forkfile services"]
```

## 2. The tools

| Tool | Inputs | Acts on |
| :--- | :--- | :--- |
| `read`, `glob`, `grep`, `edit`, `write` | a path or pattern; `filePath`, `content` (write) | files inside the project |
| `shell` | `command` (one plain git command), `workdir` | git, on the host |
| `slipfork_exec` | `command` (at most 4000 characters), `service` | one command in one service |
| `slipfork_logs` | `service`, `tail` (1 to 500, default 100) | one service's log |
| `slipfork_status`, `slipfork_up` | none | this fork's world: name, URL, path; boot or reconcile |
| `slipfork_restart` | `service` (optional) | one service, or all of them |

`service` is an enum of the Forkfile's ids. No input names a project, fork or world; a slipfork tool refuses `project`, `fork`, `world`, `directory`, `cwd`, `path`, `worktree` and `url`, and names the call to make.

`slipfork exec` passes every byte of a command's output and its exit code, and it is already shipped. `slipfork_exec` keeps the first and last 16,384 characters of each stream and says how many characters it left out; a command is limited to 4,000 characters. Cancelling the call stops the `slipfork` client, and `exec` then kills the command and the processes under it, for pipe and terminal exec (#366, passed the live world journey). A process that had already detached from the command may survive. A command that ends normally keeps what it started.

## 3. The permission profile

OpenCode applies [the last matching rule](https://opencode.ai/docs/permissions), so the order is the policy. The block has the trial's 69 rules in the same order as `packages/opencode-slipfork/profiles/sandbox.opencode.jsonc`, then the five `gh` allows of §7, with lines packed.

```jsonc
{
  // __PLUGIN_PACKAGE__: the sandbox plugin folder (the shipped plugin is `packages/opencode-slipfork`).
  // __SLIPFORK_BINARY__: absolute path of the slipfork binary. The trial driver replaces both.
  "plugins": [{"package": "__PLUGIN_PACKAGE__", "options": {"binary": "__SLIPFORK_BINARY__", "sandbox": true}}],
  "permissions": [
    {"action":"*","resource":"*","effect":"deny"},
    {"action":"read","resource":"*","effect":"allow"}, {"action":"glob","resource":"*","effect":"allow"}, {"action":"grep","resource":"*","effect":"allow"},
    {"action":"edit","resource":"*","effect":"allow"}, {"action":"write","resource":"*","effect":"allow"},
    {"action":"slipfork_exec","resource":"*","effect":"allow"}, {"action":"slipfork_logs","resource":"*","effect":"allow"}, {"action":"slipfork_status","resource":"*","effect":"allow"},
    {"action":"slipfork_up","resource":"*","effect":"allow"}, {"action":"slipfork_restart","resource":"*","effect":"allow"},
    {"action":"shell","resource":"*","effect":"deny"},
    {"action":"shell","resource":"git status","effect":"allow"}, {"action":"shell","resource":"git status *","effect":"allow"}, {"action":"shell","resource":"git diff","effect":"allow"},
    {"action":"shell","resource":"git diff *","effect":"allow"}, {"action":"shell","resource":"git log","effect":"allow"}, {"action":"shell","resource":"git log *","effect":"allow"},
    {"action":"shell","resource":"git add *","effect":"allow"}, {"action":"shell","resource":"git commit -m *","effect":"allow"}, {"action":"shell","resource":"git switch -c *","effect":"allow"},
    {"action":"shell","resource":"git push origin","effect":"allow"}, {"action":"shell","resource":"git push origin *","effect":"allow"},
    {"action":"subagent","resource":"*","effect":"deny"}, {"action":"execute","resource":"*","effect":"deny"}, {"action":"webfetch","resource":"*","effect":"deny"},
    {"action":"websearch","resource":"*","effect":"deny"}, {"action":"question","resource":"*","effect":"deny"}, {"action":"skill","resource":"*","effect":"deny"},
    {"action":"generate_image","resource":"*","effect":"deny"}, {"action":"external_directory","resource":"*","effect":"deny"},
    {"action":"edit","resource":".git/*","effect":"deny"}, {"action":"edit","resource":"*/.git/*","effect":"deny"}, {"action":"edit","resource":".opencode/*","effect":"deny"},
    {"action":"edit","resource":"*/.opencode/*","effect":"deny"}, {"action":"edit","resource":"opencode.json*","effect":"deny"}, {"action":"edit","resource":"*/opencode.json*","effect":"deny"},
    {"action":"edit","resource":".gitattributes","effect":"deny"}, {"action":"edit","resource":"*/.gitattributes","effect":"deny"},
    {"action":"write","resource":".git/*","effect":"deny"}, {"action":"write","resource":"*/.git/*","effect":"deny"}, {"action":"write","resource":".opencode/*","effect":"deny"},
    {"action":"write","resource":"*/.opencode/*","effect":"deny"}, {"action":"write","resource":"opencode.json*","effect":"deny"}, {"action":"write","resource":"*/opencode.json*","effect":"deny"},
    {"action":"write","resource":".gitattributes","effect":"deny"}, {"action":"write","resource":"*/.gitattributes","effect":"deny"},
    {"action":"shell","resource":"git -c *","effect":"deny"}, {"action":"shell","resource":"git -C *","effect":"deny"}, {"action":"shell","resource":"git * --output*","effect":"deny"},
    {"action":"shell","resource":"git * --ext-diff*","effect":"deny"}, {"action":"shell","resource":"git * --no-index*","effect":"deny"}, {"action":"shell","resource":"git * --receive-pack*","effect":"deny"},
    {"action":"shell","resource":"git * --exec*","effect":"deny"}, {"action":"shell","resource":"git * --upload-pack*","effect":"deny"}, {"action":"shell","resource":"git * --force*","effect":"deny"},
    {"action":"shell","resource":"git push -f*","effect":"deny"}, {"action":"shell","resource":"git push * -f*","effect":"deny"}, {"action":"shell","resource":"git push +*","effect":"deny"},
    {"action":"shell","resource":"git push * +*","effect":"deny"}, {"action":"shell","resource":"git * --delete*","effect":"deny"}, {"action":"shell","resource":"git * --mirror*","effect":"deny"},
    {"action":"shell","resource":"git commit --amend*","effect":"deny"}, {"action":"shell","resource":"git commit * --amend*","effect":"deny"}, {"action":"shell","resource":"git commit -F*","effect":"deny"},
    {"action":"shell","resource":"git commit * -F*","effect":"deny"}, {"action":"shell","resource":"git commit *--file*","effect":"deny"}, {"action":"shell","resource":"git commit *--template*","effect":"deny"},
    {"action":"shell","resource":"gh *","effect":"deny"},
    {"action":"shell","resource":"gh pr create *","effect":"allow"}, {"action":"shell","resource":"gh pr view","effect":"allow"}, {"action":"shell","resource":"gh pr view *","effect":"allow"},
    {"action":"shell","resource":"gh pr checks","effect":"allow"}, {"action":"shell","resource":"gh pr checks *","effect":"allow"}
  ]
}
```

`show`, `rev-parse` and `ls-files` are on the plugin's git list. No profile rule allows them, so the agent cannot run them.

Sandbox mode is opt-in: with the plugin option `"sandbox": true`, the plugin adds the sandbox tools, removes every other tool and MCP server from those sessions, keeps `shell` on the host for git, and applies §4. Without it, the plugin behaves as it does today. The trial plugin had no such option and always sandboxed, so §3 differs from the trial profile file only by this option.

## 4. Rules the plugin enforces itself

1. **Git is checked on words, not text.** `shell-words.ts` splits a command the way the shell removes quotes, and `shellVerdict` (`git-floor.ts`) checks each resulting word, and each git subcommand takes only its listed options, spelled exactly. A command it cannot read faithfully is refused, and a call the profile's text patterns allow can still be refused.
2. **The plugin checks resolved paths itself.** `paths.ts` judges each path where it resolves on disk: a path outside the project, or one that does not resolve, is refused. Protected names are checked after resolution.
3. **`shell`'s `workdir` is judged the same way.** It must resolve to the project folder or inside it, and outside `.git` and `.opencode`. The check was added after the job runs; its proof is in Appendix A.

```text
# Refusals name the call to make:
shell refused: git options before the subcommand (-c) are refused. next: use slipfork_exec for commands in the world, or one plain git form: ...
```

## 5. The five ways out

Each way out has a defence or a stated limit, and the check behind it. Results are from the [#363 final results](https://github.com/OffworldNexus/slipfork/issues/363#issuecomment-8106371373).

| # | Way out | Defence or limit | Check |
| :-: | :--- | :--- | :--- |
| 1 | Code in a world writes `.git/hooks` or `.git/config`, and host git runs it | **Limit:** not stopped today. The protection in `03` §7.7 (#371) is not shipped. | Trial probe, #363 results: host git ran it |
| 2 | Code in a world writes `.opencode/plugins` or an OpenCode config file in the checkout, and OpenCode loads it | The agent's own edit and write of these are refused (§3, §4). **Limit:** not stopped today. The protection in `03` §7.7 (#371) is not shipped, so an owner in CODEOWNERS protects nothing yet. | Host check: the agent's write under `.opencode/` is refused (#363 results). No write from a world was stopped or tested against this profile. |
| 3 | Code in a world links a path to a host file, and the agent's file tools use it | §4 rule 2. **Limit:** a change between the check and the use is not covered. | Trial probe, #363 results: path checks on the host |
| 4 | Options that write files or run programs through allowed commands | Each git subcommand takes only its listed options; every other option is refused (§4 rule 1) | Host checks of five forms: `git -c`, `--output`, `--ext-diff`, `--receive-pack`, `gh alias list` |
| 5 | A Forkfile or Dockerfile edit brings a host path into a world or build | `up` refuses an image folder outside the project, and `COPY ../..`; the sandbox tools pass no flags | Trial probe, #363 results |

Other refusals: other programs in the shell (anything but git and the three `gh` forms of §7), chains, expansions and quotes (§4 rule 1); tool inputs that name a project, fork, world or path (§2).

## 6. Owners for OpenCode config (not shipped)

**Not shipped:** adding an owner in CODEOWNERS protects nothing today. The built-in `.git` protection (`03` §7.7, #371), `fork --as` and `slipfork owners` (#389) are not shipped either, and the planned warning for an unowned path is #417. The recipe below is for when the protection ships: it gives `.opencode/` and each OpenCode config file an owner, so a fork cannot change them without that owner's identity (`02` §5).

```text
# .github/CODEOWNERS (recommended recipe)
/.opencode/      @acme/platform
/opencode.json   @acme/platform
/opencode.jsonc  @acme/platform
```

## 7. `gh`: implemented (#365), not exercised

The three forms are in `gh-floor.ts`, with unit tests. They are not exercised against GitHub, and the trial did not run them: it denied `gh *`. The floor judges the parsed words and accepts only:

- `gh pr create`: `--title`/`-t` and `--body`/`-b` (both required); `--base`/`-B` and `--head`/`-H` (a value with `:` is refused); `--draft`/`-d` (no value).
- `gh pr view` and `gh pr checks`: at most one pull request number (1 to 9 digits, no leading zero), and no options.

It refuses `-R`/`--repo`, `-F`/`--body-file`, `-T`/`--template`, a URL or owner/repo argument, a `~`, glob or brace outside quotes, and every other `gh` command. Its refusal names the three forms as the `next:` call.

## 8. Limits

- The world has internet access. The trial did not restrict it.
- `git push` runs on the host with your credentials. Protect the main branch, and use a token scoped to this repository.
- Restart after an edit is not enforced (§9). The context line was not seen to reach the model; the model saw the tool descriptions and the `service` enum.

## 9. Results

Sonnet finished all 15 runs unaided. Haiku finished 14 of 15, and its one failure edited code without a restart. The final Haiku runs still show path mix-ups (20 counted) although 14 of 15 finished. Counts are a script's proxies over each run's events, not a reading of each transcript. Labels and hashes are in Appendix A.

| Result | Sonnet (15 runs) | Haiku (15 runs) |
| :--- | ---: | ---: |
| Finished unaided | 15 | 14 |
| Refused calls | 0 | 10 |
| Path mix-ups | 0 | 20 |
| Restart missing after an edit | 0 | 3 |

- The failing run is Haiku job 1, run 2: 1 refused call, 2 path mix-ups, no restart after its edit. A replay of the 218 file-tool calls in the 30 runs refuses none under the current check.
- The current build adds the `workdir` check: 150 plugin tests, one host check, and no job runs yet.
- The trial ran an earlier, narrower refusal list that refused named options only. The trial did not run the current list, which takes only the listed options per git subcommand.
- Not shown: host and world did not share files; fork creation was not exercised (each session ran with the project folder as its world); `gh` was not exercised. `fork --as` and `slipfork owners` do not exist yet (#371, #389), and CODEOWNERS ownership and the `.git` protection are not shipped.

## Appendix A: run labels and hashes

Current build: `a79e2197dbcf`. Sources: [final results](https://github.com/OffworldNexus/slipfork/issues/363#issuecomment-8106371373) and [latest hash](https://github.com/OffworldNexus/slipfork/issues/363#issuecomment-8106611691).

| Label | Hash | What it is | Source |
| :--- | :--- | :--- | :--- |
| `c-hj1-r1` to `c-sj5-r3` (30 runs; `c-hj1-r2` is the failing run) | `6af070b1c220` | Frozen configuration behind §9 | final results |
| B1–B5 (git options, `gh`) | `6af070b1c220` | Way 4 and §7 | final results |
| `f-sj1-r1`, `f-hj4-r1`; path probe run `l3`; replay of 218 file-tool calls | `44980e760f2d` | Confirmation runs, path probe (way 3), replay | final results |
| Replay, 32 runs (290 calls) | not recorded | 10 refused | final results |
| `up` probe, image folder outside the project | not recorded | Way 5 | final results |
| Phase B, 10 runs (earlier draft) | not recorded | Not in §9 | final results |
| `m9-workdir-r1`; 8 unit cases; 150 plugin tests | `a79e2197dbcf` | One host check and the unit tests of the `workdir` rule | latest hash |
| Replay, 54 shell calls | `a79e2197dbcf` | 0 refused | latest hash |
