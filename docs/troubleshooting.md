# Troubleshooting

Most failures print one line plus a `next:` command. Start with the host verdict, then read the
remedy that matches the failing row.

```console
$ slipfork doctor
✓ Ready
  ✓  Storage     ~ · on Btrfs · instant copy-on-write forks ready
  ✓  Containers  crun 1.14.1 · rootless container sandboxing enabled
  ✓  Daemon      running · background user service active
  ✓  Domains     http://*.localhost · local domain routing active
```

```mermaid
flowchart TD
  E["a command failed"] --> D["slipfork doctor"]
  D -->|"✓ Ready"| M["read the error line and its next: remedy"]
  D -->|"✗ Storage"| B["move the project onto Btrfs"]
  D -->|"✗ Containers"| N["install crun, or enable rootless containers"]
  D -->|"✗ Daemon"| R["systemctl --user enable --now slipfork.service"]
  D -->|"✗ Domains"| S["sudo systemctl enable --now slipfork-ingress.socket"]
```

## The four doctor rows

| Row | Passing detail | Failing detail | Remedy |
| :--- | :--- | :--- | :--- |
| `Storage` | `<path> · on Btrfs · instant copy-on-write forks ready` | `<path> · not on Btrfs · instant copy-on-write forks are unavailable` | Move the project onto a Btrfs mount, then `slipfork up` |
| `Containers` | `crun <ver> · rootless container sandboxing enabled` | `crun not installed · rootless container sandboxing unavailable` | Install `crun`, then retry |
| `Containers` | same | `crun <ver> · rootless container sandboxing blocked by AppArmor` | `sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0` |
| `Containers` | same | `crun <ver> · rootless container sandboxing unavailable` | `sudo sysctl -w user.max_user_namespaces=2147483647` |
| `Daemon` | `running · background user service active` | `not running · slipfork up starts it automatically` | `systemctl --user enable --now slipfork.service` |
| `Domains` | `http://*.localhost · local domain routing active` | `http://*.localhost · local domain routing inactive` | `sudo systemctl enable --now slipfork-ingress.socket` |

`doctor` exits non-zero when any row fails, so it is safe inside a setup script. Its `--json` form
emits `{ready, checks:[{name, ok, detail, next?}]}` with the same words.

!!! info "Not on Btrfs yet?"

    You do not need to repartition. Follow
    [Mount a Btrfs workspace image in your home folder](install.md#only-on-ext4-or-xfs-mount-a-btrfs-workspace-image),
    then rerun `slipfork doctor` from inside that mount.

## Storage and container failures

| Symptom | Command |
| :--- | :--- |
| `` `/path` is not on Btrfs `` from `slipfork up` | [Mount a Btrfs workspace image](install.md#only-on-ext4-or-xfs-mount-a-btrfs-workspace-image) and move the checkout there |
| `` `/path` is not on Btrfs `` after you moved a checkout | Nothing changed: `up` refused before it adopted the old world. Move the checkout onto Btrfs, then run `slipfork up` there |
| `checkout missing — restore it or run slipfork drop <world>` in `ps` | The registry still owns a checkout that is gone. Restore it, or run `slipfork drop <world>` to delete that world |
| `crun not installed` | `sudo apt-get install crun` · `sudo dnf install crun` · `sudo pacman -S crun` · `sudo apk add crun` |
| Rootless containers blocked by AppArmor | `sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0` |
| `rootless container sandboxing unavailable` | `sudo sysctl -w user.max_user_namespaces=2147483647` |
| `Forkfile:<line>` with one `next:` | Fix that line, then `slipfork up` again |
| A build failed | `slipfork logs <image>` (or bare `slipfork logs -r`), fix the Dockerfile, then `slipfork up` |
| Lost the run id from a failure line | `slipfork logs --runs` lists every recorded run with its id, state and duration |
| A row shows `orphaned` after a `Forkfile` edit | `slipfork up` stops undeclared pods and boots the new ones |

!!! warning "Do not run worlds under `sudo`"

    The package's install hook enables the user service and the system `:80` socket as root.
    Running `slipfork up` as root puts the world outside your session and breaks the per-user
    socket.

## Daemon and domain failures

| Symptom | Command |
| :--- | :--- |
| `not running · slipfork up starts it automatically` | `systemctl --user enable --now slipfork.service`, then `systemctl --user restart slipfork` |
| Doctor is green but the URL does not answer | `sudo systemctl enable --now slipfork-ingress.socket`, then `systemctl is-active slipfork-ingress.socket` |
| `local domain routing inactive` | `sudo systemctl enable --now slipfork-ingress.socket` |
| `Address already in use` on port 80 (OS error) | `sudo ss -ltnp 'sport = :80'` and stop the other server |
| `Permission denied` binding port 80 (OS error) | `sudo systemctl enable --now slipfork-ingress.socket` |
| `400` for a host outside `.localhost` | Use `<world>.localhost` or a declared `domain` |
| `421` for an unknown `.localhost` world | `slipfork status`, then `slipfork up` in that project |
| `404` inside a known world | Check the `route` prefix and `port` in the `Forkfile` |

Never edit `/etc/hosts` for `.localhost`; the router resolves it and forwards to your daemon.

## Daemon and command failures

| Symptom | Command |
| :--- | :--- |
| `the slipfork daemon did not answer at …` (then `see daemon.log`) | `systemctl --user enable --now slipfork.service`, then `systemctl --user restart slipfork` |
| `` error: `shell` is missing a required argument: `<target>` `` | `slipfork shell <service\|resource>`; `shell` never runs without a target |
| Daemon keeps exiting | Read `<state_dir>/daemon.log`, then `slipfork doctor` |
| `the running daemon is … (…); this CLI is …` from `status` or `logs` | `slipfork up` hands the older daemon over to this build |
| `upgraded daemon <old> -> <new>` after `slipfork up` | Nothing: this CLI replaced the older daemon and your worlds kept serving |
| `world … is still booting in the running daemon` | Wait for `slipfork status` to show it ready, then `slipfork up` |
| `the packaged unit would stop the running worlds' supervisors on restart` | Run `docs/install.sh` to refresh the user unit, then `slipfork up` |
| `the running daemon (pid N) did not stop within 10 seconds` | `kill N`, then `slipfork up`; your worlds keep serving through it |
| `the running daemon at … names no pid` | `pkill -u "$USER" -f 'slipfork __daemon'`, then `slipfork up` |
| `cannot read the running daemon's worlds` | `slipfork doctor` |
| `the daemon started at … did not answer as this build` | `slipfork doctor`, then `slipfork up` |
| `this CLI's own binary … could not be stat'ed` | Reinstall slipfork, then `slipfork up` |
| `several routes match` | `slipfork open <service>` names the one route you want |
| `slipfork drop` refuses a dirty fork | `slipfork drop <name> -f` (same as `--force`) discards the checkout |
| `checkout missing` on a root or fork world | Restore the checkout to keep its data. Otherwise `slipfork drop <world>` deletes its data and rows (a root is refused while it runs; `slipfork down <world>` stops it first; a fork is stopped by `drop` itself) |
| `slipfork open` prints a URL but no browser | Open that URL on a machine with a browser |
| `cannot open <url>` | Install `xdg-open`, or open the URL manually |
| `--since` or `--until` is rejected | Pass `30s`, `5m`, `2h`, `1d`, or RFC 3339. The command exits `2` with an `error:` line and a `next:` line |
| Logs seem to jump or miss lines | Add `-t` to see each line's timestamp, then narrow with `--since` / `--until` |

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

0.2.0 has no remote pairing: local `secret()` values do the work, and `slipfork secret list` plus
`slipfork env <component>` show exactly what this world resolved.

The full OSPP v1 wire contract, with every error code and the frame that produced it, lives in
[OSPP v1](ospp.md).

## Where next

* [Under the hood](under-the-hood.md) — daemon, namespace and routing layout.
* [Install](install.md) — packages, the workspace image and the system socket.
* [CLI](cli.md) — every verb, `--json` and the terminal contract.
