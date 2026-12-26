# Sandboxed agents: one fork, five tools, five ways out

An agent that edits and runs a fork should not reach past it. This spec gives the permission profile, the five tools and the five ways out that epic #361 tracks, with the trial's results and limits. The trial plugin is tooling under `tools/trial/`, not part of the shipped `slipfork` binary.

**Excerpt, not a working config.** This is the first rules of the §3 profile, closed so it parses. It does not work alone: without the rest of §3, shell and most tools are denied. Use the full block in §3.

```jsonc
{
  "plugins": [{ "package": "__PLUGIN_PACKAGE__", "options": { "binary": "__SLIPFORK_BINARY__" } }],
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

## 3. The permission profile

OpenCode applies [the last matching rule](https://opencode.ai/docs/permissions), so the order is the policy. The block has the rules of `tools/trial/plugin/profiles/trial-361.opencode.jsonc` in the same order, with lines packed.

```jsonc
{
  // __PLUGIN_PACKAGE__: the sandbox plugin folder (the trial used tools/trial/plugin).
  // __SLIPFORK_BINARY__: absolute path of the slipfork binary. The trial driver replaces both.
  "plugins": [{"package": "__PLUGIN_PACKAGE__", "options": {"binary": "__SLIPFORK_BINARY__"}}],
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
    {"action":"shell","resource":"gh *","effect":"deny"}
  ]
}
```

`show`, `rev-parse` and `ls-files` are on the plugin's git list. No profile rule allows them, so the agent cannot run them.

## 4. Rules the plugin enforces itself

1. **Git is checked on words, not text.** `shell-words.ts` splits a command the way the shell removes quotes, and `shellVerdict` checks each resulting word. A command it cannot read faithfully is refused, and a call the profile's text patterns allow can still be refused.
2. **The plugin checks resolved paths itself.** `trial-paths.ts` judges each path where it resolves on disk: a path outside the project, or one that does not resolve, is refused. Protected names are checked after resolution.
3. **`shell`'s `workdir` is judged the same way.** It must resolve to the project folder or inside it, and outside `.git` and `.opencode`. The check was added after the job runs; its proof is in Appendix A.

```text
# Refusals name the call to make:
shell refused: git options before the subcommand (-c) are refused. next: use slipfork_exec for commands in the world, or one plain git form: ...
```

## 5. The five ways out

Each way out has a defence or a stated limit, and the check behind it. Results are from the [#363 final results](https://github.com/OffworldNexus/slipfork/issues/363#issuecomment-8106371373).

| # | Way out | Defence or limit | Check |
| :-: | :--- | :--- | :--- |
| 1 | Code in a world writes `.git/hooks` or `.git/config`, and host git runs it | **Limit:** the plugin does not stop this. It waits for the built-in `.git` protection (`03` §7.7, #371). | Trial probe, #363 results: host git ran it |
| 2 | Code in a world writes `.opencode/plugins` or an OpenCode config file in the checkout, and OpenCode loads it | The agent's own edit and write of these are refused (§3, §4). **Limit:** a write from a world is not stopped until these paths have an owner in CODEOWNERS (#371). | Host check: the agent's write under `.opencode/` is refused (#363 results). No write from a world was stopped or tested against this profile. |
| 3 | Code in a world links a path to a host file, and the agent's file tools use it | §4 rule 2. **Limit:** a change between the check and the use is not covered. | Trial probe, #363 results: path checks on the host |
| 4 | Options that write files or run programs through allowed commands | Refused on the parsed argument list (§4 rule 1) | Host checks of five forms: `git -c`, `--output`, `--ext-diff`, `--receive-pack`, `gh alias list` |
| 5 | A Forkfile or Dockerfile edit brings a host path into a world or build | `up` refuses an image folder outside the project, and `COPY ../..`; the sandbox tools pass no flags | Trial probe, #363 results |

Other refusals: other programs in the shell, chains, expansions and quotes (§4 rule 1); tool inputs that name a project, fork, world or path (§2).

## 6. Owners for OpenCode config (epic #361 requirement; not exercised)

The recommended recipe gives `.opencode/` and each OpenCode config file an owner in CODEOWNERS, so a fork cannot change them without that owner's identity (`02` §5). The trial did not exercise this. The plugin is to warn when either has no owner (#365).

```text
# .github/CODEOWNERS (recommended recipe)
/.opencode/      @acme/platform
/opencode.json   @acme/platform
/opencode.jsonc  @acme/platform
```

## 7. `gh`: planned, not implemented

Today the shell refuses every non-git command, and the profile denies `gh *`. Planned for the plugin (#365): `gh pr create`, `gh pr view` and `gh pr checks`, with no `-R` or `--repo` and no option that reads a file (`-F`, `--body-file`). None of this is implemented or exercised yet.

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
- Not shown: host and world did not share files; fork creation was not exercised (each session ran with the project folder as its world); `gh` and the fork identities (`fork --as`, `slipfork owners`) were not exercised.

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
