"""Constants, error types and provisioning dataclasses shared by every surface."""

from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path


TAG = "slipfork-dev-vm"

IMAGE_SLUG = "ubuntu-24-04-x64"

DEFAULT_REGION = "ams3"

DEFAULT_SIZE = "s-4vcpu-8gb"

DEFAULT_VOLUME_GB = 100

MIN_VOLUME_GB = 10

# DigitalOcean vendor list price as of 2026-11-16 — re-verify before relying on the cost line.
VOLUME_USD_PER_GIB_MONTH = 0.10

READY_TIMEOUT_SECONDS = 15 * 60

READY_POLL_SECONDS = 5

SSH_WAIT_TIMEOUT_SECONDS = 5 * 60

COLD_BOOT_GRACE_SECONDS = 90

DETACH_TIMEOUT_SECONDS = 5 * 60

DROPLET_DELETE_TIMEOUT_SECONDS = 2 * 60

ACCOUNT_KEY_TIMEOUT_SECONDS = 60

DOWN_POLL_TIMEOUT_SECONDS = 60

REMOTE_USER = "slipfork"

REMOTE_HOME = "/home/slipfork"

REMOTE_TREE = f"{REMOTE_HOME}/slipfork"

REMOTE_STAGING = f"{REMOTE_HOME}/.sync"

REMOTE_DEMO = f"{REMOTE_HOME}/demo"

STATE_DIR = "/var/lib/slipfork"

# The unprivileged account's cache tree (`~/.cache`, which holds the default `slipfork` state
# root) is a symlink onto the Btrfs volume, so an ordinary login-shell `slipfork` and the
# installed unit name one state root with no VM-only `--state-dir` on either side.
CACHE_SYMLINK = f"{REMOTE_HOME}/.cache"

CACHE_TARGET = f"{STATE_DIR}/home/.cache"

# The account's single state root, reached through `CACHE_SYMLINK`; the installed unit renders
# exactly this path as `--state-dir`/`--runtime-dir`.
INSTALL_BIN_DIR = "/usr/local/bin"

# systemd's per-user runtime root (`/run/user/<uid>`): the product install creates the suite user's
# runtime dir here. A field of `ProvisionConfig` so the unit tests render against a scratch root.
USER_RUNTIME_ROOT = "/run/user"

# The workspace packages whose binary targets are the shipped product.
PRODUCT_BUILD_PACKAGES = ("slipfork", "slipfork-world")

# The exact binary targets those packages must provide (asserted against `cargo metadata`).
PRODUCT_BINARIES = (
    "slipfork",
    "slipfork-world-init",
)

BUILD_PROFILE = "debug"

# `cargo metadata --format-version 1 --no-deps` is the one source of the binary target list.
PRODUCT_METADATA = "cargo metadata --format-version 1 --no-deps"

# The AppArmor profile also names these directories, so release builds (benchmarks) are attached.
PROFILE_BIN_PROFILES = ("debug", "release")

DEMO_TEMPLATE = "support/demo"

DEMO_STAMP = "slipfork-demo-stamp"

DEMO_GIT_NAME = "slipfork"

DEMO_GIT_EMAIL = "slipfork@localhost"

LOGIN_BANNER = "/etc/profile.d/slipfork-demo.sh"

SUITE_HOME = f"{STATE_DIR}/home"

# One short disk-backed test root on the Btrfs volume: `<state>/ctl/<world>/netns.sock` must fit
# the 107-byte `AF_UNIX` limit, so the suites never build it under the deeper suite `HOME`.
# The test root must BE the Btrfs mount root: suites resolve the store from the mount and
# hardcode `<root>/.slipfork-store`, so a subdirectory silently shares the parent store.
SUITE_TEST_ROOT = STATE_DIR

# A real tmpfs `XDG_RUNTIME_DIR` for suite session sockets: never `/tmp` and never disk.
SUITE_RUNTIME_DIR = "/dev/shm/slipfork-runtime"

# The Makefile `live-test` runtime base (`LIVE_RUNTIME_DIR` there): its suites leak daemons here too.
LIVE_RUNTIME_DIR = "/dev/shm/sf-live-runtime"

OWNER_HOME = f"{STATE_DIR}/root-home"

MOUNT_OPTIONS = "user_subvol_rm_allowed,noatime,nofail"

BTRFS_MAGIC = "9123683e"

TMPFS_MAGIC = "1021994"

MARKER = f"{STATE_DIR}/.slipfork-ready"

VOLUME_GLOB = "/dev/disk/by-id/scsi-0DO_Volume_*"

FSTAB = "/etc/fstab"

UDEV_AUTOMOUNT_RULE = "/etc/udev/rules.d/99-digitalocean-automount.rules"

UNIT_DIRS = ("/etc/systemd/system", "/run/systemd/system")

PACKAGES = (
    "btrfs-progs openssh-server apparmor curl ca-certificates build-essential git"
)

RUSTUP_VERSION = "1.29.3"

RUSTUP_INIT_URL = (
    "https://static.rust-lang.org/rustup/archive/"
    f"{RUSTUP_VERSION}/x86_64-unknown-linux-gnu/rustup-init"
)

RUSTUP_INIT_SHA256 = "b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55"

RUST_MIN_VERSION = "1.94.0"

# The Node.js and pnpm toolchain every droplet and every CI job pins. This is the ONE place these
# values live: CI (`.github/workflows/ci.yml`) mirrors them, and the test's `packageManager` pin is
# the pnpm the suite user runs. Node is the official linux-x64 tarball; its digest is the
# `node-v22.20.0-linux-x64.tar.xz` line of https://nodejs.org/dist/v22.20.0/SHASUMS256.txt.
NODE_VERSION = "22.20.0"

NODE_LINUX_X64_SHA256 = (
    "00bbd05e306ea68b6e13e17360d0e2f680b493ef95f2fea1c4296ff7437530bc"
)

NODE_URL = (
    f"https://nodejs.org/dist/v{NODE_VERSION}/node-v{NODE_VERSION}-linux-x64.tar.xz"
)

PNPM_VERSION = "12.25.1"

# Node unpacks here, so `node`, `npm`, `npx`, `corepack` and the global `pnpm` shim are on every
# account's default `PATH` (Ubuntu's default includes `/usr/local/bin`).
TOOLCHAIN_PREFIX = "/usr/local"

# The live suites are the Makefile's `LIVE_SUITES` (one source of truth), read through the
# `print-live-suites` target. Each suite runs one at a time (`--test-threads=1`): each boots real
# worlds on real Btrfs, so they must never share a scratch root or a pod namespace.
LIVE_SUITES_TARGET = "print-live-suites"

AUTHORIZED_KEY_USERS = ("root", REMOTE_USER)

EXCLUDED_TOP_LEVEL = frozenset({"target", "site", ".worktrees"})

SSH_AUTH_FAILURE = (
    "Permission denied (publickey",
    "Too many authentication failures",
)

SSH_HOST_KEY_FAILURE = (
    "REMOTE HOST IDENTIFICATION HAS CHANGED",
    "Host key verification failed",
)


def authorized_keys_paths(remote_home: str = REMOTE_HOME) -> tuple[str, ...]:
    """The one canonical root + suite-user `authorized_keys` enumeration."""
    return ("/root/.ssh/authorized_keys", f"{remote_home}/.ssh/authorized_keys")


class HarnessError(RuntimeError):
    """A fail-closed harness precondition, API call, or remote step failed."""


class ProvisioningError(HarnessError):
    """The remote provisioning script refused; carry its exit status to the caller."""

    def __init__(self, message: str, returncode: int) -> None:
        super().__init__(message)
        self.returncode = returncode


@dataclass(frozen=True, slots=True)
class Droplet:
    id: int
    name: str
    region: str
    size: str
    ip: str
    volume_ids: frozenset[str]


@dataclass(frozen=True, slots=True)
class Volume:
    id: str
    name: str
    region: str
    size_gb: int
    droplet_ids: frozenset[int]


@dataclass(frozen=True, slots=True)
class Size:
    slug: str
    vcpus: int | None
    memory_mib: int | None
    disk_gib: int | None
    price_monthly: float | None
    regions: tuple[str, ...]


@dataclass(frozen=True, slots=True)
class Identity:
    path: Path
    public_key: str
    public_key_file: Path


@dataclass(frozen=True, slots=True)
class ProvisionConfig:
    """Everything the provisioning script interpolates, so renderers never read globals."""

    volume_glob: str = VOLUME_GLOB
    mountpoint: str = STATE_DIR
    fstab: str = FSTAB
    udev_rule: str = UDEV_AUTOMOUNT_RULE
    unit_dirs: tuple[str, ...] = UNIT_DIRS
    marker: str = MARKER
    suite_home: str = SUITE_HOME
    test_root: str = SUITE_TEST_ROOT
    owner_home: str = OWNER_HOME
    remote_home: str = REMOTE_HOME
    remote_tree: str = REMOTE_TREE
    remote_demo: str = REMOTE_DEMO
    remote_user: str = REMOTE_USER
    cache_symlink: str = CACHE_SYMLINK
    cache_target: str = CACHE_TARGET
    login_banner: str = LOGIN_BANNER
    install_bin_dir: str = INSTALL_BIN_DIR
    user_runtime_root: str = USER_RUNTIME_ROOT
    binaries: tuple[str, ...] = PRODUCT_BINARIES
    build_profile: str = BUILD_PROFILE
    bin_profiles: tuple[str, ...] = PROFILE_BIN_PROFILES
    demo_template: str = DEMO_TEMPLATE
    demo_stamp: str = DEMO_STAMP
    demo_git_name: str = DEMO_GIT_NAME
    demo_git_email: str = DEMO_GIT_EMAIL
    mount_options: str = MOUNT_OPTIONS
    btrfs_magic: str = BTRFS_MAGIC
    packages: str = PACKAGES
    rustup_url: str = RUSTUP_INIT_URL
    rustup_sha256: str = RUSTUP_INIT_SHA256
    rust_min: str = RUST_MIN_VERSION
    node_version: str = NODE_VERSION
    node_url: str = NODE_URL
    node_sha256: str = NODE_LINUX_X64_SHA256
    pnpm_version: str = PNPM_VERSION
    toolchain_prefix: str = TOOLCHAIN_PREFIX
    apt_wait_attempts: int = 30
    apt_wait_seconds: int = 5
    device_wait_attempts: int = 30
    device_wait_seconds: int = 2
    allow_format: bool = False


PROVISION = ProvisionConfig()
