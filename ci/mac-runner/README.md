# Mac CI runner

A self-hosted GitHub Actions runner on your Mac, installed and controlled from this checkout. It runs the `mac-smoke` check by hand, and the darwin/aarch64 test leg of `mac-ci` on `develop` pushes and nightly.

Install it, then run the smoke check and watch it:

```bash
ci/mac-runner/install.sh <mac-host>
gh workflow run mac-smoke.yml --repo OffworldNexus/slipfork
gh run list --workflow mac-smoke.yml --repo OffworldNexus/slipfork --limit 1
gh run watch <id> --repo OffworldNexus/slipfork
```

`<mac-host>` is any name `ssh` can reach without a password prompt, such as an entry in `~/.ssh/config`. The workflow file must be on the default branch before `gh workflow run` can find it.

## What you get

A runner labelled `self-hosted,macOS,ARM64,slipfork-mac` for `OffworldNexus/slipfork`, kept in one folder (`~/slipfork-ci-runner`) and run by one launchd user agent. The Rust toolchain is pinned to `rust-toolchain.toml` and lives inside that folder, so the Mac's own Rust and Xcode stay as they are.

The runner takes one job at a time. Heavy builds also pass through a slot lock, and a job fails early when the disk is nearly full.

## How it fits together

```mermaid
flowchart LR
  C["Your machine<br/>install.sh"] -- "ssh, tar stream" --> F["Mac: ~/slipfork-ci-runner"]
  F --> L["launchd user agent<br/>app.offworld-nexus.slipfork.ci-runner"]
  L --> R["runner run.sh"]
  R -- "outbound HTTPS only" --> G["GitHub Actions"]
  G -- "jobs" --> R
```

The Mac accepts no inbound connections from GitHub. The runner polls GitHub over outbound HTTPS.

## Install

```bash
ci/mac-runner/install.sh <mac-host>            # install or update
ci/mac-runner/install.sh <mac-host> --dry-run  # print the plan, run nothing
```

The installer runs nine numbered steps:

1. Checks that `ssh <mac-host>` works without a password prompt.
2. Checks that your GitHub account is an admin of `OffworldNexus/slipfork`.
3. Reads the latest `actions/runner` macOS arm64 release and its sha256 digest from GitHub. It stops if the digest is missing.
4. Streams the `bin/` and `templates/` scripts to `~/slipfork-ci-runner/.stage` on the Mac.
5. Checks the Mac: tools present, job running or not, what would change.
6. Refuses if a job is running and something would change. If nothing would change, it says so and stops.
7. Fetches a registration token from GitHub, only when the runner is not registered yet.
8. Applies the setup on the Mac. The token goes in as the first line of stdin, never as an argument or into a file.
9. Waits up to 90 seconds for `slipfork-mac` to show as online, printing a line per attempt.

!!! note "Safe to re-run"
    A second run with nothing to change prints `already installed and up to date: nothing to do` and exits 0. It never cancels a running job. With a job running and a change pending, it exits 3 and changes nothing.

!!! warning "Missing tools stop the install"
    If `git`, `curl`, `tar`, `shasum` or `launchctl` is missing on the Mac, the installer names it and gives the next step. For `git`, run `xcode-select --install` on the Mac yourself, then re-run.

!!! warning "An existing ~/slipfork-ci-runner must be ours"
    If `~/slipfork-ci-runner` exists, has no marker file and holds anything except empty folders, the installer refuses and changes nothing. Move that folder away first.

The installer also refuses to act while a job runs, and it checks again before each step that changes the Mac.

## What is installed where

Everything lives under `~/slipfork-ci-runner` except one plist.

| Path | What it is |
|---|---|
| `~/slipfork-ci-runner/runner/` | The GitHub runner (`config.sh`, `run.sh`, `bin/`), its `.runner` file and its own credentials (`.credentials*`), created by `config.sh`. |
| `~/slipfork-ci-runner/runner/.env` | The environment the runner starts with (mode 600). |
| `~/slipfork-ci-runner/runner/_work/` | The runner's job workspaces (checkouts happen here). |
| `~/slipfork-ci-runner/logs/` | `agent.out.log` and `agent.err.log`, written by launchd. Read them with `ctl.sh logs`. |
| `~/slipfork-ci-runner/downloads/` | Transient: the runner tarball and rustup-init, deleted after use. |
| `~/slipfork-ci-runner/bin/` | The scripts copied from this repo: `ctl.sh`, `lib.sh`, `start-runner.sh`, the two hooks, `setup-remote.sh` and `teardown-remote.sh`. |
| `~/slipfork-ci-runner/locks/heavy/` | The heavy-build slot, present only while a job holds it. |
| `~/slipfork-ci-runner/cargo/`, `~/slipfork-ci-runner/rustup/` | `CARGO_HOME` and `RUSTUP_HOME`: the pinned Rust toolchain. |
| `~/slipfork-ci-runner/.registered` | Our record of the registration: repo URL, runner name and labels. No token. |
| `~/slipfork-ci-runner/runner.version` | The runner version that was installed. |
| `~/slipfork-ci-runner/.ci-runner-marker` | Written at install. `--purge` refuses to delete a folder without it. |
| `~/slipfork-ci-runner/.stage/` | Transient: the upload folder, removed at the end of every install or uninstall. |
| `~/Library/LaunchAgents/app.offworld-nexus.slipfork.ci-runner.plist` | The one file outside the folder: the launchd user agent. |

## Environment

`runner.env` (in `~/slipfork-ci-runner/runner/.env`) sets these for every job:

| Variable | Default | Meaning |
|---|---|---|
| `PATH` | `~/slipfork-ci-runner/cargo/bin`, then `/usr/bin`, `/bin`, `/usr/sbin`, `/sbin`, then `/opt/homebrew/bin` and `/usr/local/bin` | The pinned Rust comes first and the system directories follow. Homebrew and `/usr/local` are searched last, so existing tools are found but nothing is installed there. |
| `CARGO_HOME` | `~/slipfork-ci-runner/cargo` | Cargo's home, private to the runner. |
| `RUSTUP_HOME` | `~/slipfork-ci-runner/rustup` | Rustup's home, private to the runner. |
| `LANG`, `LC_ALL` | `en_US.UTF-8` | Locale for jobs. |
| `ACTIONS_RUNNER_HOOK_JOB_STARTED` | `~/slipfork-ci-runner/bin/hook-job-started.sh` | Runs before each job: free-space check and heavy-build slot. |
| `ACTIONS_RUNNER_HOOK_JOB_COMPLETED` | `~/slipfork-ci-runner/bin/hook-job-completed.sh` | Runs after each job: releases the slot if this job holds it. |
| `CI_RUNNER_MIN_FREE_GB` | `10` | A job fails before it starts when the runner's volume has less free space than this. |
| `CI_RUNNER_LOCK_WAIT_SECS` | `3600` | How long a job waits for the heavy-build slot (and the shared slot, if any) before it fails. |
| `CI_RUNNER_SHARED_SLOT` | unset | Set only when you install with `CI_RUNNER_SHARED_SLOT=<dir> install.sh`: see "Sharing the Mac". |

The scripts also read these. You do not set them in `runner.env`:

| Variable | Read by | Meaning |
|---|---|---|
| `HOME` | every script | All paths derive from it. It must be an absolute path made of letters, digits, `.`, `_`, `/` and `-`. |
| `GITHUB_REPOSITORY`, `GITHUB_RUN_ID` | the started hook | Recorded in the slot so `ctl.sh status` can show which job holds it. The runner sets them per job. |
| `ACTIONS_RUNNER_INPUT_TOKEN` | `config.sh` only | Carries the registration or removal token into `config.sh` for one call. It is never stored. |
| `NO_COLOR` | `install.sh`, `uninstall.sh` | Turns off colour. Colour is also off on any stream that is not a terminal. |

## Day to day

Control the runner over ssh with `ctl.sh`:

```bash
ssh <mac-host> '~/slipfork-ci-runner/bin/ctl.sh status'          # launchd, job, slot, free GB, version, registered
ssh <mac-host> '~/slipfork-ci-runner/bin/ctl.sh logs -f'         # follow the agent logs
ssh <mac-host> '~/slipfork-ci-runner/bin/ctl.sh stop'            # refuses while a job runs
ssh <mac-host> '~/slipfork-ci-runner/bin/ctl.sh start'
ssh <mac-host> '~/slipfork-ci-runner/bin/ctl.sh restart'         # also refuses while a job runs
```

`stop` and `restart` refuse with `a job is running` and touch nothing. `stop --force` and `restart --force` kill the job and every process it started, then free the heavy-build slot. Use them only when you mean to cancel the job.

`status` reports the installed runner version. The runner updates itself after that, so the version can change without a reinstall.

The same things with plain launchd, on the Mac:

```bash
launchctl bootout gui/$(id -u)/app.offworld-nexus.slipfork.ci-runner
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/app.offworld-nexus.slipfork.ci-runner.plist
launchctl kickstart gui/$(id -u)/app.offworld-nexus.slipfork.ci-runner
```

A `stop` lasts until you `start` the runner again or the next login, when launchd loads the agent again.

!!! note "The runner updates itself"
    The installer does not pin or disable the runner's self-update. The sha256 check covers the first install only; later updates are the runner's own.

## Locks, hooks and disk

Before each job, `hook-job-started.sh` does two things, in order. It fails the job if the runner's volume has less than `CI_RUNNER_MIN_FREE_GB` free. Then it takes the heavy-build slot by creating `~/slipfork-ci-runner/locks/heavy` with `mkdir`, which is atomic, and records the holder's pid, repo, run id and start time.

If a live process holds the slot, the hook polls every 5 seconds for up to `CI_RUNNER_LOCK_WAIT_SECS`, then fails the job. A slot whose holder is gone is stale and is reclaimed. A slot with no pid yet is waited for during its first 15 seconds, then treated as stale.

After each job, `hook-job-completed.sh` removes the slot only if this job holds it. It always exits 0, so it never fails a job.

With one runner the runner already takes one job at a time. The slot is a second guard for heavy builds if another process ever shares this folder.

## Sharing the Mac

The Mac may already run another self-hosted runner or a tool that caps heavy builds with its own slot directories. This runner never touches another runner's folder, launchd agent or name: it has its own folder, label and runner name.

To make jobs wait for that tool, name one of its slot directories at install time:

```bash
CI_RUNNER_SHARED_SLOT=/tmp/heavy.lock.3 ci/mac-runner/install.sh <mac-host>
```

After its own slot, each job then takes that directory with `mkdir` and writes an `info` file (holder, purpose, time, pid) into it. It waits up to `CI_RUNNER_LOCK_WAIT_SECS` when it is held, and gives its own slot back if that fails.

The job releases it only when the directory is still the one it created (same inode, recorded in `~/slipfork-ci-runner/locks/shared-held`). A directory taken by anyone else is never removed.

!!! note "Re-run install.sh with the same variable"
    The value lives in the runner's `.env`. A later `install.sh` without it removes the line.

## Uninstall

```bash
ci/mac-runner/uninstall.sh <mac-host>           # stop, deregister, keep ~/slipfork-ci-runner
ci/mac-runner/uninstall.sh <mac-host> --purge   # also delete ~/slipfork-ci-runner
ci/mac-runner/uninstall.sh <mac-host> --dry-run
```

The uninstaller refuses while a job runs and never cancels one. It stops the launch agent, removes the plist, and asks the runner to deregister itself. If deregistering fails, it warns you: delete the `slipfork-mac` runner under the repo's Settings > Actions > Runners.

!!! danger "--purge deletes the runner and its Rust toolchain"
    `--purge` prints a red multi-line banner before anything is touched, and deletes the whole folder: the runner, `_work`, the logs and the Rust toolchain. It refuses a folder that is a symlink or has no `.ci-runner-marker`. This cannot be undone.

## Requirements and limits

- An Apple silicon (arm64) Mac. The downloaded runner is the `osx-arm64` build.
- A logged-in GUI session. The runner is a launchd *user* agent: with nobody logged in, or after a reboot before login, there is no runner.
- The Mac must be awake. A sleeping Mac is an offline runner, and jobs queue until it wakes.
- No `sudo`, ever. The installer runs as your normal user.
- Nothing else on the Mac changes. The installer never touches Xcode or `xcode-select` (it only reads `xcode-select -p`), the default Ruby, the login keychain, System Settings, other LaunchAgents or LaunchDaemons, or Homebrew and gem installs.
- If a tool is missing, the installer stops and names it. It never installs `git`, `uv`, Node or anything else with brew or gem.

## Security

!!! danger "A self-hosted runner runs what the workflows tell it to"
    On a public repository, a self-hosted runner executes any job that an approved workflow starts, on your Mac, with your Mac user's rights. Treat this runner as a machine that runs repository code.

Rules that keep this safe:

- The Mac job lives only in two workflows. `mac-smoke.yml` runs on `workflow_dispatch` only; `mac-ci.yml` runs on pushes to `develop`, nightly and `workflow_dispatch`. No workflow that runs on `pull_request` may use the `slipfork-mac` label.
- Watch the Mac legs with `gh run list --workflow mac-ci.yml --repo OffworldNexus/slipfork`: a failed nightly or `develop` run does not file an issue by itself.
- In repo settings, under Actions > General > Fork pull request workflows, require approval for all outside collaborators.
- A maintainer must read every pull request that touches `.github/workflows/` before approving its workflow runs.
- Keep the Mac user account non-admin if you can. The runner folder holds the runner's own credentials (`.runner` and `.credentials*`), and anyone who controls a job controls that account.
- The registration and removal tokens are never stored. They exist only in memory and in the environment of `config.sh`.

Anyone with write access to this repository can dispatch a branch copy of the smoke or `mac-ci` workflow, and that copy runs on the Mac. An `environment: slipfork-mac` with required reviewers on these jobs would close that (a repository setting). Write access to the repository is therefore trust in the Mac.

The rustup-init checksum comes from the same origin as the binary, so it catches corruption, not tampering with that origin.

## How this was verified

`bash ci/mac-runner/tests/run.sh` runs on Linux against a throwaway `HOME` under `/var/tmp`. It covers the idempotent re-run, a change that touches only `.env`, refusal while a job runs, stop `--force` killing a job's child processes, the hooks and slot rules, purge safety, the registration record, the refusal to adopt a foreign folder, and the `install.sh --dry-run` plan with no colour codes off a terminal. A fixture runner tarball stands in for the real one, and no test contacts GitHub or ssh.

The launchd and macOS-specific steps are not covered by that test: `launchctl`, BSD tools, and execution under the Mac's bash 3.2. Your first install and the `mac-smoke` run are the first real exercise of them.

The `--skip rust,launchd` option of `setup-remote.sh` exists only for the local test and for partial installs. Do not use it for a normal install.
