# Slipfork

Slipfork runs an app and its databases from one `Forkfile`, on Btrfs subvolumes and `crun`, without Docker. `slipfork fork` clones code, dependencies and data together.

## Always

- **`specs/` is the contract.** If it does not settle something, report `blocked` with options. Never guess, and never build a fallback around the gap.
- **Work only in the worktree you were given**, by absolute path. `/home/remy/offworld-nexus/slipfork` itself belongs to the conductor.
- **Test the real thing:** no mocks or fakes.
- **Before 1.0, delete what you replace.** No aliases, no deprecation.
- **`README.md` and `docs/` describe only what the shipped binary does.**
- **This repository is public.** Never name clients or private repositories in it.
- **Build in `/var/tmp/<branch>-target`,** never in the repository or on `/tmp`, which is RAM. Delete only literal paths you own.
- **`Permission denied: shell` is about one command.** Run the parts separately, then report the denied one. Do not look for another route.

## Load the skill before you start

| Work | Skill |
|---|---|
| Design, code or review | `engineering-laws` |
| Rust | `rust-standards` |
| Tests, or the lab VM | `testing` |
| CLI output, specs or docs | `dx-first` |
| Commits, branches and PRs | `git-workflow` |
| GitHub issues | `issue-tracker` |
| Briefing agents, test budget, reports | `dispatch` |

`TESTING_PLAN.md` is the testing contract. `.opencode/LESSONS.md` lists known kernel, Btrfs and host traps: search it when something behaves strangely.
