# Troubleshooting

Most failures print one line plus a `next:` command. Start with the host verdict, then read the
remedy that matches the failing row.

```console
$ slipfork doctor
✓ Ready
  ✓  Storage         ~/slipfork/demo · on Btrfs · this folder works
  ✓  Containers      crun 1.14.1 · rootless container sandboxing enabled
  ✓  Daemon          running · background user service active
  ✓  Domains         http://*.localhost · local domain routing active
  ✓  Process limits  81/12288 tasks · nofile 1048576
```

```mermaid
flowchart TD
  E["a command failed"] --> D["slipfork doctor"]
  D -->|"✓ Ready"| M["read the error line and its next: remedy"]
  D -->|"✗ Storage"| B["cd into a listed Btrfs mount, or mount a workspace image"]
  D -->|"✗ Containers"| N["install crun, or enable rootless containers"]
  D -->|"✗ Daemon"| R["enable the user service (block below)"]
  D -->|"✗ Domains"| S["enable the :80 ingress socket (block below)"]
  D -->|"✗ or ⚠ Process limits"| P["raise the task cap (section below)"]
```

## The five doctor rows

| Row | When it fails, it says | Remedy |
| :--- | :--- | :--- |
| `Storage` | `<folder> · not on Btrfs · this folder is on <fstype>` | `cd` into a Btrfs mount listed under `Btrfs mounts:`, then run `slipfork up` there (block below) |
| `Storage` | `<folder> · not on Btrfs · no writable Btrfs mount found on this machine` | Mount a Btrfs workspace image ([Install guide](install.md#only-on-ext4-or-xfs-mount-a-btrfs-workspace-image)), then rerun the doctor |
| `Containers` | `crun not installed · rootless container sandboxing unavailable` | Install `crun`, then retry (block in the next section) |
| `Containers` | `crun <ver> · … blocked by AppArmor` | Lift the AppArmor restriction (the AppArmor block below) |
| `Containers` | `crun <ver> · … sandboxing unavailable` | Raise the user namespace limit (the user namespaces block below) |
| `Daemon` | `not running · slipfork up starts it automatically` | Enable the user service (the Daemon block below) |
| `Domains` | `http://*.localhost · local domain routing inactive` | Enable the `:80` ingress socket (the Domains block below) |
| `Process limits` `⚠` | `nproc soft 1500 (below 2048)` | A warning only: `doctor` still exits `0`; read [Out of process slots](#out-of-process-slots) |
| `Process limits` `✗` | `pids 3900/4096 (95%)` | Raise the task cap (the [Out of process slots](#out-of-process-slots) section) |

**Blocked by AppArmor.** This changes a kernel setting until the next reboot.

```bash
# Containers: crun blocked by AppArmor
sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0
```

**Sandboxing unavailable.** This changes a kernel setting until the next reboot.

```bash
# Containers: user namespace limit too low
sudo sysctl -w user.max_user_namespaces=2147483647
```

**Daemon not running.** This enables the user service and starts it now.

```bash
# Daemon: user service not enabled
systemctl --user enable --now slipfork.service
```

**Domains inactive.** This enables the `:80` ingress socket and starts it now; it needs root.

```bash
# Domains: ingress socket not enabled
sudo systemctl enable --now slipfork-ingress.socket
```

**After any fix above,** boot the world again.

```bash
# any row: boot the project
slipfork up
```

A passing row reads like the `slipfork doctor` output above, with `✓` instead of `✗`.

The Storage row adds a `Btrfs mounts:` line listing the Btrfs mounts you can write to whenever one exists (read-only, container and `/snap` mounts are left out), and names the one to `cd` into:

```console
$ cd ~
$ slipfork doctor
✗ 1 issue(s) found
  ✗  Storage         ~ · not on Btrfs · this folder is on ext4
     Btrfs mounts: ~/slipfork · /mnt/data
     next: cd ~/slipfork, then run `slipfork up` there
  ✓  Containers      crun 1.14.1 · rootless container sandboxing enabled
  ✓  Daemon          running · background user service active
  ✓  Domains         http://*.localhost · local domain routing active
  ✓  Process limits  81/12288 tasks · nofile 1048576
```

`doctor` exits non-zero when any `✗` row fails, so it is safe inside a setup script. A `⚠` row still exits `0`.

Its `--json` form carries `ready`, `cwd_ok`, `btrfs_mounts` and `checks:[{name, ok, detail, next?}]`, with the same words. `cwd_ok` is the Storage verdict for this folder.

The `Process limits` entry adds `warn` and its raw `limits`.

!!! info "Not on Btrfs yet?"

    You do not need to repartition. Follow
    [Mount a Btrfs workspace image in your home folder](install.md#only-on-ext4-or-xfs-mount-a-btrfs-workspace-image),
    then `cd` into the mount that `slipfork doctor` lists under `Btrfs mounts:` and run it there.

## Storage and container failures

| Symptom | Remedy |
| :--- | :--- |
| `` `/path` is not on Btrfs `` from `slipfork up` | `cd` into the Btrfs mount that `slipfork doctor` lists under `Btrfs mounts:`, then run `slipfork up` there. With no mount listed, [mount a Btrfs workspace image](install.md#only-on-ext4-or-xfs-mount-a-btrfs-workspace-image) first |
| `` `/path` is not on Btrfs `` after you moved a checkout | Nothing changed: the boot refused before it adopted the old world. `cd` into a Btrfs mount that `slipfork doctor` lists, move the checkout there, then run `slipfork up` there |
| `` the store `/path` is not on Btrfs `` from `slipfork fork` | `cd` into a Btrfs mount that `slipfork doctor` lists, move the checkout there, boot it with `slipfork up`, then rerun the command |
| `checkout missing — restore it, run slipfork drop <world>, or run slipfork gc` in `ps` | The registry still owns a checkout that is gone. Restore it, delete that world (the drop block below), or run `slipfork gc`, which deletes the gone-checkout worlds it can and lists each one it keeps under `kept`; `slipfork gc --dry-run` previews it first |
| `crun not installed` | Install `crun` with your package manager (block below) |
| Rootless containers blocked by AppArmor | Lift the restriction (the AppArmor block above) |
| `rootless container sandboxing unavailable` | Raise the limit (the user namespaces block above) |
| `Forkfile:<line>` with one `next:` | Fix that line, then boot again |
| A build failed | Read the image's build log, fix the Dockerfile, then boot again (block below) |
| Lost the run id from a failure line | List every recorded run with its id, state and duration (block below) |
| A row shows `orphaned` after a `Forkfile` edit | Boot again: undeclared pods stop and the new ones boot |

**`crun not installed`.** Install `crun` with your distro's package manager.

```bash
sudo apt-get install crun      # Debian, Ubuntu
sudo dnf install crun          # Fedora, RHEL, Rocky, Alma
sudo pacman -S crun            # Arch Linux
sudo apk add crun              # Alpine
```

**A build failed.** Read the log of the image that failed, then fix its Dockerfile.

```bash
slipfork logs <image>          # one image's build log
slipfork logs -r               # the failed run, replayed after a cold boot
```

**Lost the run id.** This lists every recorded run with its id, state and duration.

```bash
slipfork logs --runs
```

**Checkout missing.** `drop` deletes one world's data and rows. `gc` deletes the gone-checkout worlds it can and keeps the rest under `kept`, so preview it first.

```bash
slipfork drop <world>          # delete one world's data and rows
slipfork gc --dry-run          # list what gc would delete, and what it keeps
slipfork gc                    # delete what it can
```

!!! warning "Do not run worlds under `sudo`"

    The package's install hook enables the user service and the system `:80` socket as root.
    Running `slipfork up` as root puts the world outside your session and breaks the per-user
    socket.

## Out of process slots

When the kernel refuses a new task, the command stops with one line:

```text
error: the host ran out of process slots: the per-user process limit was reached
next: slipfork doctor
```

Your session's cgroup has a `pids.max` cap on how many processes and threads it may run. Every world, pod, build step and test run counts against it, so many at once can fill it.

Add `-v` to see the raw OS error, such as `Resource temporarily unavailable (os error 11)`, on a `runtime:` row above `next:`. The plain line never shows it.

The line names that cgroup and its count only when it is at least 95% full, because then the cap is what refused the spawn. Otherwise another limit refused it, such as the per-user `RLIMIT_NPROC`: check the `nproc soft` fact in the `Process limits` row.

Run `slipfork doctor` to read the `Process limits` row. It warns (`⚠`) or fails (`✗`) on these facts:

| Fact | Warn `⚠` | Fail `✗` |
| :--- | :--- | :--- |
| Task cap (`pids.max`) | below 2048 | — |
| Process soft limit (`nproc`) | below 2048 | — |
| Tasks in use | 80% or more | 95% or more |
| Refused spawns | more than 0 | — |
| Open-file soft limit (`nofile`) | below 1024 | — |
| `pid_max`, `threads-max` | below 32768 | — |

A warning row looks like this, and it still exits `0`:

```console
  ⚠  Process limits  nproc soft 1500 (below 2048)
     next: see https://offworldnexus.github.io/slipfork/troubleshooting/#out-of-process-slots
```

Raise the task cap for your user manager. This needs root and persists across reboots.

```bash
# System scope, so use sudo and not `systemctl --user`.
# $(id -u) is your numeric user id; 16384 is an example value above your task count.
sudo systemctl set-property user@$(id -u).service TasksMax=16384
systemctl show user@$(id -u).service -p TasksMax
```

Raise the open-file limit for new login sessions. Log out and back in after editing.

```bash
# Check the hard limit first with `ulimit -Hn`; this line raises the current shell only.
ulimit -n 1048576
```

```text
# /etc/security/limits.d/90-slipfork.conf
# replace your-user with your login name
your-user  soft  nofile  1048576
```

Then run `slipfork doctor` and boot again with `slipfork up`.

## Daemon and domain failures

| Symptom | Remedy |
| :--- | :--- |
| `not running · slipfork up starts it automatically` | Enable the user service (the Daemon block above), then restart it (block below) |
| Doctor is green but the URL does not answer | Enable the ingress socket, then check that it is active (block below) |
| `http://*.localhost · local domain routing inactive` | Enable the ingress socket (the Domains block above) |
| `Address already in use` on port 80 (OS error) | Find the process holding port 80 (block below), then stop that other server |
| `Permission denied` binding port 80 (OS error) | Enable the ingress socket (the Domains block above) |
| `400` for a host outside `.localhost` | Use `<world>.localhost` or a declared `domain` |
| `421` for an unknown `.localhost` world | Check the status, then boot the project in that folder (block below) |
| `404` inside a known world | Check the `route` prefix and `port` in the `Forkfile` |

**Restart the daemon.** This restarts the daemon; your running worlds keep serving.

```bash
systemctl --user restart slipfork
```

**Doctor is green, but the URL does not answer.** Enable the ingress socket, then check that it is active.

```bash
sudo systemctl enable --now slipfork-ingress.socket
systemctl is-active slipfork-ingress.socket
```

**Port 80 already in use.** This lists the process holding port 80; it changes nothing.

```bash
sudo ss -ltnp 'sport = :80'
```

**Unknown `.localhost` world.** This shows what is running; boot the project from its folder.

```bash
slipfork status
slipfork up
```

Never edit `/etc/hosts` for `.localhost`; the router resolves it and forwards to your daemon.

## Daemon and command failures

| Symptom | Remedy |
| :--- | :--- |
| `the slipfork daemon did not answer at …` (then `see daemon.log`) | Enable the user service and restart it (the Daemon blocks above) |
| `error: the host ran out of process slots: …` | Raise the task cap (the [Out of process slots](#out-of-process-slots) section) |
| `` error: no image's build context holds the project root `` | Run `shell` or `exec` from a folder inside an image's build context, or name the target (block below) |
| Daemon keeps exiting | Read `<state_dir>/daemon.log`, then run the doctor (block below) |
| `the running daemon is … (…); this CLI is …` from `status` or `logs` | Boot again: the boot hands the older daemon over to this build |
| `upgraded daemon <old> -> <new>` after `slipfork up` | Nothing: this CLI replaced the older daemon and your worlds kept serving |
| `world … is still booting in the running daemon` | Wait until the status shows it ready, then boot again |
| `the packaged unit would stop the running worlds' supervisors on restart` | Refresh the user unit with the installer, then boot again (block below) |
| `the running daemon (pid N) did not stop within 10 seconds` | Stop that daemon by its pid, then boot again (block below) |
| `the running daemon at … names no pid` | Stop your slipfork daemon by name, then boot again (block below) |
| `cannot read the running daemon's worlds` | Run the doctor (block below) |
| `the daemon started at … did not answer as this build` | Run the doctor, then boot again |
| `this CLI's own binary … could not be stat'ed` | Reinstall slipfork, then boot again |
| `several routes match` | Open the one route you want by name (block below) |
| `slipfork drop` refuses a dirty fork | Discard the checkout with `-f` (block below) |
| `slipfork drop` refuses a fork with commits that exist only in it | Run the printed `next:` git command, then `slipfork drop` again (block below) |
| `checkout missing` on a root or fork world | Restore the checkout to keep its data, delete the world (the drop block above), or run `slipfork gc` to delete the gone-checkout worlds it can; `slipfork gc --dry-run` previews it and lists what it keeps |
| `slipfork open` prints a URL but no browser | Open that URL on a machine with a browser |
| `cannot open <url>` | Install `xdg-open`, or open the URL manually |
| `--since` or `--until` is rejected | Pass `30s`, `5m`, `2h`, `1d`, or RFC 3339. The command exits `2` with an `error:` line and a `next:` line |
| Logs seem to jump or miss lines | Add `-t` to see each line's timestamp, then narrow with `--since` / `--until` |

**Check the host.** The doctor names the failing row and its remedy.

```bash
slipfork doctor
```

**Run it from an image's folder, or name the target.** A folder no build context holds refuses, and a database or cache always takes its name.

```bash
cd backend && slipfork shell   # a folder inside the image's build context
slipfork shell <target>        # a service, image, database or cache name
```

**Daemon did not stop in time.** This stops the slipfork daemon; your worlds keep serving.

```bash
kill N                         # N: the pid named in the message
```

**Daemon has no pid on record.** This stops your slipfork daemon; your worlds keep serving.

```bash
pkill -u "$USER" -f 'slipfork __daemon'
```

**Packaged unit is stale.** Run the installer from a checkout to refresh the user unit.

```bash
sh docs/install.sh
```

**Several routes match.** Name the one route you want.

```bash
slipfork open <service>
```

**Dirty fork.** This discards the fork's checkout, including uncommitted changes.

```bash
slipfork drop <name> -f        # same as --force
```

**Commits only in the fork.** `drop` names each branch (or detached `HEAD`) that holds commits no other ref keeps, and prints one `next:` git command. Run that command, which stores each holder in the project under a new name (`slipfork/<fork>/<branch>`, `slipfork/<fork>/detached`, `slipfork/<fork>/stash-<n>`, or a tag under `refs/tags/slipfork/<fork>/`) and never moves an existing ref, then run `slipfork drop <name>` again. Pushed commits and the project's own refs, stash entries and tags count as kept.

```bash
slipfork drop <name> -f        # discards those commits too
```

!!! note "Dropping a world whose checkout is gone"

    `slipfork drop <world>` deletes its data and rows. A root is refused while it runs, so run
    `slipfork down <world>` first; `drop` stops a fork itself.

    `slipfork gc` deletes the gone-checkout worlds it can and lists each one it keeps under `kept`, with its reason.

`slipfork status` reads the daemon, not a cache, so a service it cannot prove is never shown as
running.

## `.slipfork/` or `.forks/` in `git status`

A boot inside a git work tree adds both to the repository's exclude file, so they stay out of
`git status` and `git add -A`. Slipfork never edits `.gitignore`.

!!! tip "Share the rule with your team"

    Add `/.slipfork/` and `/.forks/` to your `.gitignore` yourself, so every clone ignores them too.

| Symptom | Cause | Fix |
| :--- | :--- | :--- |
| `?? .slipfork/` or `?? .forks/` in `git status` | The project was not in a git work tree at boot, or the exclude file could not be written (the boot printed a note naming it) | Make the named file writable, then run `slipfork down` and `slipfork up` so the boot writes the lines |
| `.forks/` still exists after `slipfork drop` | Another fork or entry is still inside it | `slipfork ps` lists what remains; the directory goes once it is empty |

## Remote pairing

`slipfork auth` pairs this machine with a CI endpoint and prints the URL to open. Each refusal
prints one `error:` line and one `next:` line. The record is `ospp.json` in the state directory:
`~/.local/state/slipfork/ospp.json` by default, or `$XDG_STATE_HOME/slipfork/ospp.json` when
`XDG_STATE_HOME` is set.

| Symptom | Cause | Fix |
| :--- | :--- | :--- |
| `error: this machine has no OSPP endpoint` | No URL was given and no record is saved | Run `slipfork auth <endpoint-url>` |
| `error: cannot read the pairing record: <cause>` | The saved `ospp.json` is corrupt, or its mode is not `0600` | Delete it, then run `slipfork auth <endpoint-url>` |
| `error: this machine is already paired with <URL>` | The saved record names another endpoint | Delete `~/.local/state/slipfork/ospp.json`, then pair the new URL |
| `error: the pairing window closed before anyone approved it` | Nobody approved the URL within 120 seconds | Run `slipfork auth` again and approve it |
| `error: endpoint is not a valid ospp-v1 URL` | Not `wss://`, or `ws://` off loopback, or it carries credentials, a query or a fragment | Use `wss://`, or `ws://` on `localhost`, `127.0.0.1` or `::1` |

A server `error` frame prints the lines listed for its code in [OSPP v1 errors](ospp.md#errors).
The full OSPP v1 wire contract is in [OSPP v1](ospp.md).

## Where next

* [Under the hood](under-the-hood.md) — daemon, namespace and routing layout.
* [Install](install.md) — packages, the workspace image and the system socket.
* [CLI](cli.md) — every verb, `--json` and the terminal contract.
