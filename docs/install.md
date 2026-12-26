# Install

Slipfork is a Linux CLI built on Btrfs subvolumes and rootless `crun`; `slipfork doctor` checks the host and names the exact remedy for anything missing.

```console
$ curl -fsSL https://offworldnexus.github.io/slipfork/install.sh | sh
$ slipfork doctor
✓ Ready
```

## Only on ext4 or XFS: mount a Btrfs workspace image {#only-on-ext4-or-xfs-mount-a-btrfs-workspace-image}

<a id="on-ext4-or-xfs-mount-a-btrfs-workspace-image-in-your-home-folder"></a>

!!! info "Skip this section if your disk is already Btrfs"

    Check the filesystem under your checkout:

    ```bash
    findmnt -no FSTYPE -T .
    ```

    If it prints `btrfs`, do nothing here — your checkout already sits on Btrfs, so continue with [Packages](#packages).

Slipfork needs Btrfs. This recipe creates a Btrfs image file for machines whose disk is ext4 or XFS.

The mount point is `$WS` (`~/slipfork`), and a systemd `.mount` unit keeps it mounted across reboots.

```bash
WS="$HOME/slipfork"   # where the Btrfs image is mounted
IMG="$WS.img"

sudo apt install btrfs-progs                 # Debian/Ubuntu; dnf: btrfs-progs, zypper: btrfsprogs, pacman: btrfs-progs
sudo install -d -o "$USER" -g "$(id -gn)" "$WS"
truncate -s 64G "$IMG" && mkfs.btrfs -q -f "$IMG"

UNIT="$(systemd-escape --path --suffix=mount "$WS")"
sudo tee "/etc/systemd/system/$UNIT" >/dev/null <<EOF
[Unit]
Description=Slipfork Btrfs workspace image

[Mount]
What=$IMG
Where=$WS
Type=btrfs
Options=loop,user_subvol_rm_allowed,noatime,compress=zstd,discard=async

[Install]
WantedBy=multi-user.target
EOF
sudo systemctl daemon-reload && sudo systemctl enable --now "$UNIT"
sudo chown "$USER:$(id -gn)" "$WS"
```

!!! warning "Do not run this now"

    Only for later, when the image needs more room. It assumes `$WS` and `$IMG` from the snippet above, in the same shell.

    ```bash
    truncate -s +64G "$IMG"
    sudo losetup -c "$(losetup -j "$IMG" | cut -d: -f1)"
    sudo btrfs filesystem resize max "$WS"
    ```

Images are sparse and `discard=async` returns freed blocks, so dropping a fork gives the space back.

A fresh Btrfs top level is root-owned, so the final `chown` makes `$WS` writable for `slipfork up` and `doctor`.

Run the doctor inside the checkout you will boot:

```bash
slipfork doctor
```

Storage passes only when that folder is itself on Btrfs; its `Btrfs mounts:` line lists the other mounts you can `cd` into. [Troubleshooting](troubleshooting.md) maps each failed row to its remedy.

## Packages

The installer adds the signed repository and installs the package. Once the repository is configured, pick your distro's command:

=== "Debian, Ubuntu"

    ```bash
    sudo apt-get install -y slipfork
    ```

=== "Fedora, RHEL, Rocky, Alma"

    ```bash
    sudo dnf install -y slipfork
    ```

=== "openSUSE"

    ```bash
    sudo zypper install -y slipfork
    ```

=== "Alpine"

    ```bash
    sudo apk add slipfork
    ```

=== "Arch Linux"

    ```bash
    sudo pacman -S --needed slipfork
    ```

Verify with the same two commands on every distro:

```console
$ slipfork --version
$ slipfork doctor
✓ Ready
```

On Debian, Ubuntu, Fedora, RHEL, Rocky, Alma, openSUSE and Arch, the package enables your user daemon (`slipfork.service`) and the `:80` socket (`slipfork-ingress.socket`) for the user who ran `sudo`. It also enables linger, so the daemon keeps running after you log out.

Packages ship `slipfork`, `slipfork-lsp` and `slipfork-world-init`, with man pages for `slipfork` and `slipfork-lsp`. They depend on `crun`, `slirp4netns` and `btrfs-progs`.

!!! note "Alpine: set the ingress user yourself"

    Alpine uses OpenRC, and `apk` runs install hooks without `SUDO_USER`, so the hook cannot name you.
    The ingress fails closed until you set it:

    ```console
    $ printf 'SLIPFORK_INGRESS_USER=%s\n' "$(id -un)" | sudo tee /etc/conf.d/slipfork-ingress
    $ sudo rc-update add slipfork-ingress default
    $ sudo rc-service slipfork-ingress start
    ```

## Tarball, no root

```console
$ curl -fsSL https://offworldnexus.github.io/slipfork/install.sh | sh -s -- --user
```

This unpacks `slipfork`, `slipfork-lsp` and `slipfork-world-init` under `~/.local/bin` and, on systemd, enables and starts your user daemon. The `:80` ingress needs root, so a `--user` install has no `.localhost` URL on port 80; use a VM you control when you cannot get root.

`--prefix <dir>` unpacks under another absolute directory you own instead of `~/.local`.

`--version 0.2.0` pins the package manager when you omit `--user` and `--prefix`. With either flag, the installer unpacks an archive, and it refuses an overridden archive without its digest. Pin that archive with both `SLIPFORK_ARCHIVE_URL` and `SLIPFORK_SHA256`:

```console
$ curl -fsSL https://offworldnexus.github.io/slipfork/install.sh | SLIPFORK_ARCHIVE_URL=<versioned tarball> SLIPFORK_SHA256=<sha256> sh -s -- --user --version 0.2.0
```

## Editors and LSP

Every package installs `slipfork-lsp` beside `slipfork`. The Vim/Neovim plugin and the Zed extension live in [the repository](https://github.com/OffworldNexus/slipfork/tree/develop/editors); Zed currently installs its extension as a dev extension.

The language server provides diagnostics, hover and format-on-save on Linux, macOS and Windows. The CLI itself is Linux-only because worlds need Btrfs and Linux namespaces.

## Upgrading {#upgrading}

Install the new package, or run `make install` from a checkout, and keep working. The next
`slipfork up` hands the running daemon over to the new build:

```sh
slipfork up
# upgraded daemon 0.2.0 -> 0.2.1
```

The old daemon stops and the new one starts. Your running worlds keep serving: each world's
supervisor outlives the daemon, so the new daemon adopts it.

The process and the URL stay the same, with no reboot. If the packaged unit did not start the
daemon, requests to a running world queue during the swap rather than fail, so its URL keeps
answering.

Restarting the packaged unit (`systemctl --user restart slipfork`) leaves slipfork unreachable for
30 to 73 ms with no world running (median 40 ms), and for 31 to 60 ms with one world running
(median 50 ms), in our tests. A browser request in that moment can be reset, so reload the page if it fails once.

If the packaged unit did not start the daemon and no world is running, `slipfork up`'s handover leaves slipfork unreachable for 40 to 69 ms (median 50 ms).

If a request is still running at the restart, new requests wait for it and are then reset, which took about 0.5 s in our test.

!!! info "A world still booting"

    A handover never interrupts a boot. If a world is still booting, the handover refuses with
    one `next:` line: wait for `slipfork status` to show it ready, then run `slipfork up`.

Under the packaged user unit, the handover is `systemctl --user restart slipfork`. The unit stops
only the daemon (`KillMode=process`), so the same is true for `systemctl --user stop slipfork` and
for the stop that `make install` runs before it starts a dev daemon.

`slipfork status` and `slipfork logs` only read. Against an older daemon they refuse with
`next: slipfork up` and change nothing.

## Uninstall

```console
$ sudo apt-get remove slipfork       # Debian, Ubuntu
$ sudo dnf remove slipfork           # Fedora, RHEL, Rocky, Alma
$ sudo zypper remove slipfork        # openSUSE
$ sudo apk del slipfork              # Alpine
$ sudo pacman -Rns slipfork          # Arch
```

The package removes the binaries and stops the units. Worlds stay in `<btrfs_mount>/.slipfork-store` (with this recipe, `~/slipfork/.slipfork-store`), and local secrets stay under `$XDG_STATE_HOME/slipfork`.

To reclaim the space, run the purge script from a repository checkout:

```bash
scripts/purge-store.sh <store>
```

## Where next

* [Tutorial](tutorial.md) — build a Python API, add a database, add a front and fork it.
* [Troubleshooting](troubleshooting.md) — one line and one remedy for every failed check.
* [CLI](cli.md) — every verb and the terminal contract.
