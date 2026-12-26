"""Shared lab for the `do_vm.py` unit tests: the in-process harness and bounded-wait patching."""

from __future__ import annotations

import contextlib
import getpass
import importlib
import io
import json
import os
import pkgutil
import shlex
import shutil
import subprocess
import sys
import tempfile
import unittest
from dataclasses import dataclass
from pathlib import Path
from unittest import mock

from bin_scripts import (
    SCRIPT_DOCTL,
    SCRIPT_SSH,
    OWNER_KEY,
    PUBLIC_KEY,
    _write_executable,
)

TOOLS_DIR = Path(__file__).resolve().parent.parent
REPO_ROOT = TOOLS_DIR.parent
TOOL = TOOLS_DIR / "do_vm.py"

if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

# The tests never charge the real per-branch lab VM ledger.
_BUDGET_LAB = tempfile.TemporaryDirectory(prefix="slipfork-vm-budget-")
os.environ["SLIPFORK_VM_BUDGET_DIR"] = _BUDGET_LAB.name

import do_vm  # noqa: E402  (after the sys.path insert: `do_vm` is the package under tools/)

_DO_VM_MODULES = tuple(
    importlib.import_module(info.name)
    for info in pkgutil.iter_modules(do_vm.__path__, prefix="do_vm.")
)


def patch_constant(monkeypatch: _MonkeyPatch, name: str, value: object) -> None:
    """Patch one module-level constant in every `do_vm` module that reads it by name.

    The bounded waits are imported by name into the module that uses them, so patching only
    `do_vm.config` would never reach the loop; every owner is patched instead.
    """
    owners = [module for module in _DO_VM_MODULES if hasattr(module, name)]
    assert owners, f"no do_vm module defines {name}"
    for module in owners:
        monkeypatch.setattr(module, name, value)


def do_vm_source() -> str:
    """Every harness source file (the shim and the `do_vm/` package), concatenated."""
    files = [TOOL, *sorted((TOOLS_DIR / "do_vm").glob("*.py"))]
    return "\n".join(path.read_text(encoding="utf-8") for path in files)


from do_vm.cli import main
from do_vm.config import BUILD_PROFILE, DEMO_TEMPLATE, PRODUCT_BINARIES, ProvisionConfig
from do_vm.identity import load_identity
from do_vm.render_volume import render_volume_signature_step
from do_vm.suite import read_live_suites


@dataclass
class Result:
    code: int
    stdout: str
    stderr: str


@dataclass
class Harness:
    root: Path
    home: Path
    state: Path
    doctl_log: Path
    ssh_log: Path

    def run(self, *args: str, env: dict[str, str] | None = None) -> Result:
        out, err = io.StringIO(), io.StringIO()
        with (
            mock.patch.dict(os.environ, env or {}),
            contextlib.redirect_stdout(out),
            contextlib.redirect_stderr(err),
        ):
            try:
                code = main(list(args))
            except SystemExit as exit_error:
                code = int(exit_error.code or 0)
        return Result(code, out.getvalue(), err.getvalue())

    def doctl_calls(self) -> list[str]:
        return _lines(self.doctl_log)

    def ssh_calls(self) -> list[str]:
        return _lines(self.ssh_log)

    def write_state(self, name: str, value: object) -> None:
        (self.state / name).write_text(json.dumps(value), encoding="utf-8")

    def existing(self) -> None:
        """State for one tagged droplet attached to one tagged volume."""
        self.write_state("droplet.json", _droplet_state())
        self.write_state("volume.json", _volume_state())

    def key_file(self, name: str = "owner.pub", content: str = OWNER_KEY) -> Path:
        path = self.root / name
        path.write_text(content, encoding="utf-8")
        return path

    def materialize_identity(self) -> Path:
        return load_identity(None, materialize=True).path

    def suite_exits(self, package: str, code: int) -> None:
        """Make the script VM's `cargo test -p <package>` run a real `sh` script that exits `code`."""
        scripts = self.state / "suites"
        scripts.mkdir(exist_ok=True)
        (scripts / f"{package}.sh").write_text(f"exit {code}\n", encoding="utf-8")

    def clear_suites(self) -> None:
        """Every suite passes again: remove the scripts `suite_exits` wrote."""
        for script in (self.state / "suites").glob("*.sh"):
            script.unlink()

    def ready_probe(self, script: str) -> None:
        """Make the script VM's readiness probe run one real script from `tools/tests/suites/`."""
        shutil.copyfile(
            TOOLS_DIR / "tests" / "suites" / script, self.state / "ready-probe.sh"
        )

    def suite_files(self) -> None:
        # `cmd_test` reads LIVE_SUITES through `make` in the harness root, so it needs the Makefile.
        shutil.copyfile(REPO_ROOT / "Makefile", self.root / "Makefile")
        for package, test in read_live_suites(REPO_ROOT):
            path = self.root / f"crates/{package}/tests/{test}.rs"
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("#[test]\nfn live() {}\n", encoding="utf-8")


def _lines(path: Path) -> list[str]:
    if not path.is_file():
        return []
    return [line for line in path.read_text(encoding="utf-8").splitlines() if line]


def run_bash(
    script: str, bin_dir: Path, **env: str
) -> subprocess.CompletedProcess[str]:
    """Run a rendered snippet under real `bash` with `bin_dir` first on `PATH`."""
    bin_dir.mkdir(parents=True, exist_ok=True)
    return subprocess.run(
        ["bash", "-c", script],
        text=True,
        capture_output=True,
        check=False,
        env={
            **os.environ,
            "PATH": f"{bin_dir}:{os.environ['PATH']}",
            **env,
        },
    )


def _git_init(root: Path) -> None:
    env = {**os.environ, "GIT_CONFIG_GLOBAL": "/dev/null"}
    subprocess.run(["git", "init", "-b", "develop"], cwd=root, check=True, env=env)
    for key, value in (("user.email", "test@example.com"), ("user.name", "Test")):
        subprocess.run(["git", "config", key, value], cwd=root, check=True, env=env)


def _droplet_state() -> list[dict[str, object]]:
    return [
        {
            "id": 9001,
            "name": "slipfork-dev-vm",
            "region": {"slug": "ams3"},
            "size": {"slug": "s-4vcpu-8gb"},
            "volume_ids": ["vol-123"],
            "networks": {"v4": [{"type": "public", "ip_address": "203.0.113.10"}]},
        }
    ]


def _volume_state() -> list[dict[str, object]]:
    return [
        {
            "id": "vol-123",
            "name": "slipfork-dev-vm",
            "region": {"slug": "ams3"},
            "size_gigabytes": 100,
            "tags": ["slipfork-dev-vm"],
            "droplet_ids": [9001],
        }
    ]


def _only(calls: list[str], needle: str) -> str:
    matches = [call for call in calls if needle in call]
    assert len(matches) == 1, f"expected exactly one {needle!r} call, got {matches}"
    return matches[0]


def _deletions(calls: list[str]) -> list[str]:
    return [
        call
        for call in calls
        if "compute droplet delete" in call or "compute volume delete" in call
    ]


def _signature_bin(tmp_path: Path) -> Path:
    bin_dir = tmp_path / "scriptbin"
    bin_dir.mkdir(exist_ok=True)
    _write_executable(
        bin_dir / "blkid",
        """#!/bin/sh
case "$*" in
  *"-s TYPE"*)
    printf '%s' "${SCRIPT_BLKID_TYPE:-}"
    printf '%s' "${SCRIPT_BLKID_ERR:-}" >&2
    exit "${SCRIPT_BLKID_RC:-2}" ;;
  *"-s UUID"*)
    printf '%s' "${SCRIPT_BLKID_UUID:-uuid-1}"
    exit "${SCRIPT_BLKID_UUID_RC:-0}" ;;
esac
exit 9
""",
    )
    _write_executable(
        bin_dir / "dd",
        '#!/bin/sh\nprintf \'%s\' "${SCRIPT_DD_STDERR:-}" >&2\nexit "${SCRIPT_DD_RC:-0}"\n',
    )
    _write_executable(
        bin_dir / "wipefs",
        '#!/bin/sh\nprintf \'%s\' "${SCRIPT_WIPEFS_OUT:-}"\nexit "${SCRIPT_WIPEFS_RC:-0}"\n',
    )
    _write_executable(
        bin_dir / "mkfs.btrfs",
        '#!/bin/sh\nprintf \'%s\\n\' "$*" >> "$SCRIPT_MKFS_LOG"\nexit 0\n',
    )
    return bin_dir


def _run_signature_step(
    tmp_path: Path,
    device: Path,
    env: dict[str, str],
    *,
    allow_format: bool,
) -> subprocess.CompletedProcess[str]:
    config = ProvisionConfig(
        allow_format=allow_format,
        device_wait_attempts=1,
        device_wait_seconds=0,
    )
    script = (
        f"volume_device={shlex.quote(str(device))}\n"
        + render_volume_signature_step(config)
    )
    return run_bash(
        script,
        _signature_bin(tmp_path),
        SCRIPT_MKFS_LOG=str(tmp_path / "mkfs.log"),
        **env,
    )


def _mkfs_calls(tmp_path: Path) -> list[str]:
    return _lines(tmp_path / "mkfs.log")


MIB = 1024 * 1024


ZERO_8MIB = b"\0" * (8 * MIB)


NONZERO_IN_MIB_1_TO_8 = b"\0" * MIB + b"\1" + b"\0" * (7 * MIB - 1)


def _demo_config(tmp_path: Path, **overrides: str) -> object:
    """A `ProvisionConfig` whose tree, demo, and script home all live under `tmp_path`."""
    tree = tmp_path / "tree"
    template = tree / DEMO_TEMPLATE
    template.mkdir(parents=True)
    for name, body in {
        "snow.yml": "images: []\n",
        "Dockerfile": "FROM scratch AS app\n",
        "README.md": "the tracked demo\n",
        "slipfork.toml": 'project = "demo"\n',
        ".gitignore": ".pnpm-store/\nnode_modules/\n",
    }.items():
        (template / name).write_text(body, encoding="utf-8")
    home = tmp_path / "home"
    home.mkdir(exist_ok=True)
    values: dict[str, str] = {
        "remote_tree": str(tree),
        "remote_demo": str(tmp_path / "demo"),
        "remote_home": str(home),
        "remote_user": getpass.getuser(),
        # Scratch runtime root: a rendered product install never touches the host's /run/user.
        "user_runtime_root": str(tmp_path / "run-user"),
    }
    values.update(overrides)
    return ProvisionConfig(**values)


def _product_binaries_tree(config: object) -> Path:
    """Create the built binaries under the configured `target/<profile>`."""
    sources = Path(config.remote_tree) / "target" / BUILD_PROFILE
    sources.mkdir(parents=True)
    for binary in PRODUCT_BINARIES:
        _write_executable(sources / binary, "#!/bin/sh\nexit 0\n")
    return sources


def _run_step(
    script: str, bin_dir: Path, tmp_path: Path, **env: str
) -> subprocess.CompletedProcess[str]:
    return run_bash(
        script,
        bin_dir,
        SCRIPT_COMMAND_LOG=str(tmp_path / "commands.log"),
        PATH=f"{bin_dir}:{os.environ['PATH']}",
        **env,
    )


def _git_demo(demo: Path, *args: str) -> str:
    return subprocess.run(
        ["git", "-C", str(demo), *args],
        capture_output=True,
        text=True,
        check=True,
        env={**os.environ, "GIT_CONFIG_GLOBAL": "/dev/null"},
    ).stdout


class _MonkeyPatch:
    """Minimal stdlib stand-in for pytest's monkeypatch fixture."""

    def __init__(self) -> None:
        self._undo: list = []

    def setattr(self, target: object, name: str, value: object) -> None:
        old = getattr(target, name)
        self._undo.append(lambda: setattr(target, name, old))
        setattr(target, name, value)

    def setenv(self, name: str, value: str) -> None:
        old = os.environ.get(name)
        self._undo.append(
            lambda: (
                os.environ.__setitem__(name, old)
                if old is not None
                else os.environ.pop(name, None)
            )
        )
        os.environ[name] = value

    def chdir(self, path: Path) -> None:
        old = os.getcwd()
        self._undo.append(lambda: os.chdir(old))
        os.chdir(path)

    def undo(self) -> None:
        while self._undo:
            self._undo.pop()()


class HarnessCase(unittest.TestCase):
    """Base for every do_vm harness test: script `doctl`/`ssh` on PATH, bounded waits zeroed."""

    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.tmp_path = Path(self._tmp.name)
        self.monkeypatch = _MonkeyPatch()
        self.addCleanup(self.monkeypatch.undo)
        tmp_path = self.tmp_path
        monkeypatch = self.monkeypatch

        self.gate_lock = tmp_path / "vm-gate.lock"
        root = tmp_path / "repo"
        root.mkdir()
        _git_init(root)
        home = tmp_path / "home"
        home.mkdir()
        bin_dir = tmp_path / "bin"
        bin_dir.mkdir()
        state = tmp_path / "state"
        state.mkdir()
        doctl_log = tmp_path / "doctl.log"
        ssh_log = tmp_path / "ssh.log"
        _write_executable(bin_dir / "doctl", SCRIPT_DOCTL)
        _write_executable(bin_dir / "ssh", SCRIPT_SSH)
        (state / "ssh-keys.json").write_text(
            json.dumps(
                [
                    {"id": 101, "name": "bench-key", "public_key": PUBLIC_KEY},
                    {"id": 202, "name": "owner-laptop", "public_key": OWNER_KEY},
                ]
            ),
            encoding="utf-8",
        )
        for name, value in {
            "PATH": f"{bin_dir}:{os.environ['PATH']}",
            "HOME": str(home),
            "GIT_CONFIG_GLOBAL": "/dev/null",
            "SCRIPT_STATE_DIR": str(state),
            "SCRIPT_DOCTL_LOG": str(doctl_log),
            "SCRIPT_SSH_LOG": str(ssh_log),
            # A per-test lock file: the in-process suites never contend with a lead's live gate.
            "SLIPFORK_VM_GATE_LOCK": str(self.gate_lock),
            "SLIPFORK_VM_GATE_HELD": "",
            "SLIPFORK_VM_GATE_TIMEOUT": "5",
        }.items():
            monkeypatch.setenv(name, value)
        monkeypatch.chdir(root)
        monkeypatch.setattr(sys, "stdin", io.StringIO(""))
        for name, value in {
            "READY_POLL_SECONDS": 0,
            "READY_TIMEOUT_SECONDS": 0,
            "SSH_WAIT_TIMEOUT_SECONDS": 0,
            "COLD_BOOT_GRACE_SECONDS": 0,
            "DETACH_TIMEOUT_SECONDS": 0,
            "DROPLET_DELETE_TIMEOUT_SECONDS": 0,
            "ACCOUNT_KEY_TIMEOUT_SECONDS": 0,
            "DOWN_POLL_TIMEOUT_SECONDS": 0,
        }.items():
            patch_constant(monkeypatch, name, value)
        self.harness = Harness(root, home, state, doctl_log, ssh_log)
