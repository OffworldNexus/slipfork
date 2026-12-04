"""Bash renderers for provisioning: authorized_keys, banner, product, cloud-init."""

from __future__ import annotations

from do_vm.config import ProvisionConfig, PROVISION
from do_vm.shell import authorized_key_entries, sh_quote
from do_vm.render_toolchain import render_toolchain_install
from do_vm.render_volume import (
    render_volume_discovery,
    render_automount_teardown,
    render_volume_signature_step,
)


def render_install_authorized_keys(config: ProvisionConfig = PROVISION) -> str:
    """Install the key blob on stdin for root and the suite user (one canonical enumeration).

    Each `user path` pair carries both facts the step needs, so no account-database lookup
    (`getent passwd`/`id`) runs to rediscover a home directory this harness already names. The
    pair is passed as two positional words, so a path that needs quoting survives the shell.
    """
    pairs = " ".join(
        f"{sh_quote(user)} {sh_quote(path)}"
        for user, path in authorized_key_entries(config.remote_home)
    )
    return f"""\
set -euo pipefail
_key_blob=$(mktemp)
cat > "$_key_blob"
set -- {pairs}
while [ "$#" -gt 0 ]; do
  _user=$1
  _path=$2
  shift 2
  _home=${{_path%/.ssh/authorized_keys}}
  install -d -m 700 -o "$_user" -g "$_user" "$_home/.ssh"
  touch "$_path"
  chmod 600 "$_path"
  chown "$_user:$_user" "$_path"
  cat "$_key_blob" >> "$_path"
  sort -u -o "$_path" "$_path"
done
rm -f "$_key_blob"
"""


def render_login_banner(config: ProvisionConfig = PROVISION) -> str:
    """The one login banner provisioning writes: the account plus the demo's shipped verbs.

    The banner is a guard, not an advert: it prints only when the seeded demo directory exists
    and a `slipfork` is on `PATH`, so a host brought up by provisioning alone (before `sync`
    seeds the demo and installs the CLI) never claims something that is not there.
    """
    return f"""\
# Slipfork dev-VM quickstart banner, written by `tools/do_vm.py` provisioning (harness-owned).
if [ -n "${{BASH_VERSION:-}}" ] && [ -t 1 ]; then
  _slipfork_account=$(id -un)
  if {{ [ "$_slipfork_account" = "{config.remote_user}" ] ||
       [ "$_slipfork_account" = "root" ]; }} &&
     [ -d {sh_quote(config.remote_demo)} ] && command -v slipfork >/dev/null 2>&1; then
    cat <<'SLIPFORK'

Slipfork demo — account: {config.remote_user} (from root: sudo -iu {config.remote_user})
  cd ~/demo
  slipfork
  slipfork up
  slipfork ps
SLIPFORK
  fi
  unset _slipfork_account
fi
"""


def render_product_install(config: ProvisionConfig = PROVISION) -> str:
    """Install the product binaries, release a daemon from an older build, then hand `:80` over.

    `slipfork daemon install` is the only writer of `slipfork-ingress.socket` +
    `slipfork.service` and of `/etc/apparmor.d/slipfork`; this script never renders a unit or a
    profile body, it installs the executables the AppArmor attachment names, then enables the
    product's own units (`systemctl --user` for the per-user daemon, `systemctl` for `:80`) and
    asserts they are active. Every branch
    fails closed: a missing binary, a non-`active` socket unit, an unloaded profile, or a
    denied unprivileged `CLONE_NEWUSER` exits non-zero. Builds that do not ship a
    `daemon` verb yet are probed with `daemon install --help`: they install the binaries,
    print one skip line, and leave the socket/profile/userns assertions to M3.40.
    """
    sources = f'  _source={sh_quote(f"{config.remote_tree}/target/{config.build_profile}")}/"$_binary"'
    installs = "\n".join(
        [
            '  if [ ! -x "$_source" ]; then',
            "    echo \"slipfork: $_source is missing or not executable; run 'tools/do_vm.py test' to build the product binaries\" >&2",
            "    exit 1",
            "  fi",
            f'  if ! cmp -s "$_source" {sh_quote(config.install_bin_dir)}/"$_binary"; then',
            f'    install -o root -g root -m 0755 "$_source" {sh_quote(config.install_bin_dir)}/"$_binary"',
            "  fi",
        ]
    )
    exe = f"{sh_quote(config.install_bin_dir)}/slipfork"
    user = sh_quote(config.remote_user)
    user_home = sh_quote(config.remote_home)
    runtime_root = config.user_runtime_root
    as_user = (
        f"runuser -u {user} -- env HOME={user_home} "
        f'XDG_RUNTIME_DIR="{runtime_root}/$_slipfork_uid" '
        f'DBUS_SESSION_BUS_ADDRESS="unix:path={runtime_root}/$_slipfork_uid/bus" '
    )
    return f"""\
set -euo pipefail
for _binary in {" ".join(config.binaries)}; do
{sources}
{installs}
done
if {exe} daemon install --help >/dev/null 2>&1; then
  _slipfork_uid=$(id -u {user})
  # A linger-enabled user manager owns `slipfork.service`; `--ingress` names the same account
  # through SUDO_UID so the template unit's `User=` is the suite user, never root.
  loginctl enable-linger {user}
  install -d -o {user} -g {user} -m 700 "{runtime_root}/$_slipfork_uid"
  {as_user}{exe} daemon install
  {as_user}systemctl --user daemon-reload
  {as_user}systemctl --user enable --now slipfork
  SUDO_UID="$_slipfork_uid" SUDO_GID="$(id -g {user})" {exe} daemon install --ingress
  systemctl daemon-reload
  systemctl enable --now slipfork-ingress.socket
  if _socket_state=$(systemctl is-active slipfork-ingress.socket); then
    _socket_rc=0
  else
    _socket_rc=$?
  fi
  if [ "$_socket_rc" -ne 0 ] || [ "$_socket_state" != "active" ]; then
    echo "slipfork: systemctl is-active slipfork-ingress.socket reported '${{_socket_state:-no output}}' (rc $_socket_rc), not active" >&2
    exit 1
  fi
  if ! {as_user}systemctl --user is-active slipfork >/dev/null; then
    echo "slipfork: the per-user slipfork.service is not active; next: loginctl enable-linger {user} && sudo -iu {user} systemctl --user enable --now slipfork" >&2
    exit 1
  fi
  if _aa_status=$(aa-status); then
    _aa_rc=0
  else
    _aa_rc=$?
  fi
  if [ "$_aa_rc" -ne 0 ]; then
    echo "slipfork: aa-status failed (rc $_aa_rc): $_aa_status" >&2
    exit 1
  fi
  case "$_aa_status" in
    *slipfork*) ;;
    *)
      echo "slipfork: the slipfork userns profile is not loaded (aa-status has no slipfork profile):" >&2
      printf '%s\\n' "$_aa_status" >&2
      exit 1
      ;;
  esac
  if ! runuser -u {sh_quote(config.remote_user)} -- unshare --user \\
    --map-user="$(id -u {sh_quote(config.remote_user)})" \\
    --map-group="$(id -g {sh_quote(config.remote_user)})" -- true; then
    echo "slipfork: unprivileged userns creation is still denied for {config.remote_user}" >&2
    exit 1
  fi
else
  echo 'product install: this build has no `daemon` mode yet; skipping :80 socket activation (M3.40)' >&2
fi
"""


def render_provision_script(config: ProvisionConfig = PROVISION) -> str:
    """One idempotent provisioning script, embedded verbatim in cloud-init and re-run over SSH."""
    banner_body = render_login_banner(config)
    return f"""\
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive

_apt_ok=0
for _attempt in $(seq 1 {config.apt_wait_attempts}); do
  if apt-get update; then
    _apt_ok=1
    break
  fi
  sleep {config.apt_wait_seconds}
done
if [ "$_apt_ok" -ne 1 ]; then
  echo 'slipfork: apt-get update failed after {config.apt_wait_attempts} attempts' >&2
  exit 1
fi
_apt_ok=0
for _attempt in $(seq 1 {config.apt_wait_attempts}); do
  if apt-get install -y --no-install-recommends {config.packages}; then
    _apt_ok=1
    break
  fi
  sleep {config.apt_wait_seconds}
done
if [ "$_apt_ok" -ne 1 ]; then
  echo 'slipfork: package installation failed; apt-cache policy:' >&2
  apt-cache policy {config.packages} >&2
  exit 1
fi

if ! id -u {sh_quote(config.remote_user)} >/dev/null 2>&1; then
  useradd --create-home --shell /bin/bash {sh_quote(config.remote_user)}
fi
{render_volume_discovery(config)}
{render_automount_teardown(config)}
{render_volume_signature_step(config)}
mkdir -p {sh_quote(config.mountpoint)}
if [ -f {sh_quote(config.fstab)} ]; then
  awk '$2 != "{config.mountpoint}"' {config.fstab} > {config.fstab}.slipfork
  mv {sh_quote(config.fstab)}.slipfork {sh_quote(config.fstab)}
fi
printf 'UUID=%s {sh_quote(config.mountpoint)} btrfs %s 0 0\\n' "$_uuid" "{config.mount_options}" >> {sh_quote(config.fstab)}
if _mount_options=$(findmnt -no OPTIONS {sh_quote(config.mountpoint)}); then
  if ! printf ',%s,' "$_mount_options" | grep -q ',user_subvol_rm_allowed,' ||
     ! printf ',%s,' "$_mount_options" | grep -q ',noatime,'; then
    mount -o remount,user_subvol_rm_allowed,noatime {sh_quote(config.mountpoint)}
  fi
else
  mount {sh_quote(config.mountpoint)}
fi

_verify_options=$(findmnt -no OPTIONS {sh_quote(config.mountpoint)})
case ",$_verify_options," in
  *,user_subvol_rm_allowed,*) ;;
  *)
    echo "slipfork: {sh_quote(config.mountpoint)} is mounted without user_subvol_rm_allowed: $_verify_options" >&2
    exit 1
    ;;
esac
case ",$_verify_options," in
  *,noatime,*) ;;
  *)
    echo "slipfork: {sh_quote(config.mountpoint)} is mounted without noatime: $_verify_options" >&2
    exit 1
    ;;
esac
_magic=$(stat -f -c %t {sh_quote(config.mountpoint)})
if [ "$_magic" != "{config.btrfs_magic}" ]; then
  echo "slipfork: statfs({sh_quote(config.mountpoint)}) f_type is 0x$_magic, not 0x{config.btrfs_magic} (btrfs)" >&2
  exit 1
fi
rm -f {sh_quote(config.marker)}

install -d -o {sh_quote(config.remote_user)} -g {sh_quote(config.remote_user)} {sh_quote(config.suite_home)}
install -d -o {sh_quote(config.remote_user)} -g {sh_quote(config.remote_user)} -m 700 {sh_quote(config.suite_home)}/tmp
install -d -o {sh_quote(config.remote_user)} -g {sh_quote(config.remote_user)} -m 700 {sh_quote(config.test_root)}
install -d -o root -g root -m 700 {sh_quote(config.owner_home)}
install -d -o root -g root -m 700 {sh_quote(config.owner_home)}/tmp
chown {sh_quote(config.remote_user)}:{sh_quote(config.remote_user)} {sh_quote(config.mountpoint)}

# The account's cache tree (`~/.cache`) lives on the Btrfs volume, so an ordinary login-shell
# `slipfork` resolves the same `<state_dir>/run/daemon.sock` the installed unit serves, with no
# VM-only `--state-dir` flag on either side.
install -d -o {sh_quote(config.remote_user)} -g {sh_quote(config.remote_user)} -m 700 {sh_quote(config.cache_target)}
if [ -L {sh_quote(config.cache_symlink)} ]; then
  _cache_target=$(readlink {sh_quote(config.cache_symlink)})
  if [ "$_cache_target" != "{sh_quote(config.cache_target)}" ]; then
    echo "slipfork: {sh_quote(config.cache_symlink)} points at $_cache_target, not {sh_quote(config.cache_target)}" >&2
    exit 1
  fi
elif [ -e {sh_quote(config.cache_symlink)} ]; then
  echo "slipfork: {sh_quote(config.cache_symlink)} is a real directory, not the {sh_quote(config.cache_target)} symlink; move it aside and re-run provisioning" >&2
  exit 1
else
  ln -s {sh_quote(config.cache_target)} {sh_quote(config.cache_symlink)}
  chown -h {sh_quote(config.remote_user)}:{sh_quote(config.remote_user)} {sh_quote(config.cache_symlink)}
fi
_cache_magic=$(stat -f -c %t {sh_quote(config.cache_symlink)})
if [ "$_cache_magic" != "{config.btrfs_magic}" ]; then
  echo "slipfork: {sh_quote(config.cache_symlink)} resolves to a filesystem with f_type 0x$_cache_magic, not 0x{config.btrfs_magic} (btrfs)" >&2
  exit 1
fi

if [ "$(uname -m)" != "x86_64" ]; then
  echo "slipfork: the pinned rustup-init asset targets x86_64, not $(uname -m)" >&2
  exit 1
fi
_rustup_dir=$(mktemp -d)
chmod 755 "$_rustup_dir"
_rustup_init="$_rustup_dir/rustup-init"
curl -fsSL --retry 3 -o "$_rustup_init" "{config.rustup_url}"
_rustup_sha=$(sha256sum "$_rustup_init" | awk '{{print $1}}')
if [ "$_rustup_sha" != "{config.rustup_sha256}" ]; then
  echo "slipfork: rustup-init digest mismatch for {config.rustup_url}: expected {config.rustup_sha256}, got $_rustup_sha" >&2
  rm -rf "$_rustup_dir"
  exit 1
fi
chmod 755 "$_rustup_init"
runuser -u {sh_quote(config.remote_user)} -- env HOME={sh_quote(config.remote_home)} \\
  CARGO_HOME={sh_quote(config.remote_home)}/.cargo \\
  RUSTUP_HOME={sh_quote(config.remote_home)}/.rustup \\
  "$_rustup_init" -y --profile minimal --default-toolchain {config.rust_min} --no-modify-path
rm -rf "$_rustup_dir"
_cargo_version=$(runuser -u {sh_quote(config.remote_user)} -- {sh_quote(config.remote_home)}/.cargo/bin/cargo --version)
_cargo_number=$(printf '%s' "$_cargo_version" | awk '{{print $2}}')
if [ "$(printf '%s\\n%s\\n' "{config.rust_min}" "$_cargo_number" | sort -V | head -n 1)" != "{config.rust_min}" ]; then
  echo "slipfork: cargo $_cargo_number is older than {config.rust_min}: $_cargo_version" >&2
  exit 1
fi

{render_toolchain_install(config)}
if command -v docker >/dev/null 2>&1; then
  echo "slipfork: docker is installed; the lab VM must prove the Docker-free path" >&2
  exit 1
fi
apparmor_parser --version

# Ubuntu restricts unprivileged user namespaces through AppArmor; a world needs them to create
# its own net/ipc/pid namespaces with `--keep-caps`.
install -d -m 0755 /etc/sysctl.d
cat > /etc/sysctl.d/99-slipfork-userns.conf <<'SLIPFORK_SYSCTL'
kernel.apparmor_restrict_unprivileged_userns=0
SLIPFORK_SYSCTL
if [ -e /proc/sys/kernel/apparmor_restrict_unprivileged_userns ]; then
  sysctl -w kernel.apparmor_restrict_unprivileged_userns=0
fi
if ! runuser -u {sh_quote(config.remote_user)} -- unshare --user --map-current-user --keep-caps --net -- true; then
  echo "slipfork: unprivileged user namespaces are denied for {config.remote_user}; set kernel.apparmor_restrict_unprivileged_userns=0 and re-run provisioning" >&2
  exit 1
fi

# One harness-owned login banner. The AppArmor `userns` profile is not rendered here: it is a
# product artifact written by `slipfork daemon install` (see `render_product_install`).
# The banner names `~/demo`, so it is installed only while the tree carries that template.
if [ -d {sh_quote(config.remote_tree)}/{config.demo_template} ]; then
  _banner_tmp=$(mktemp)
  cat > "$_banner_tmp" <<'SLIPFORK_BANNER'
{banner_body.rstrip()}
SLIPFORK_BANNER
  if [ ! -f {sh_quote(config.login_banner)} ] || ! cmp -s {sh_quote(config.login_banner)} "$_banner_tmp"; then
    install -o root -g root -m 644 "$_banner_tmp" {sh_quote(config.login_banner)}
  fi
  rm -f "$_banner_tmp"
fi

printf 'ready\\n' > {sh_quote(config.marker)}
chown {sh_quote(config.remote_user)}:{sh_quote(config.remote_user)} {sh_quote(config.marker)}
"""


def cloud_init(config: ProvisionConfig = PROVISION) -> str:
    """Wrap the idempotent provisioning script in a single cloud-init `runcmd` chain."""
    body = "\n".join(
        f"      {line}" for line in render_provision_script(config).splitlines()
    )
    return f"#cloud-config\nruncmd:\n  - - bash\n    - -lc\n    - |-\n{body}\n"
