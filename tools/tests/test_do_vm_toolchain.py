"""The pinned toolchain step: one set of pins, a digest gate before any unpack, and a no-op rerun.

Real `bash`, real `curl` (a `file://` URL) and the host's real `node` and `pnpm` stand in for the
droplet. Nothing is mocked: the digest test proves the fail-closed path on real bytes, and the
no-op test proves a second run changes nothing when both pins are already on disk.
"""

from __future__ import annotations

import os
import shutil
import subprocess
from pathlib import Path

from do_vm_support import HarnessCase, run_bash
from do_vm.config import (
    NODE_LINUX_X64_SHA256,
    NODE_URL,
    NODE_VERSION,
    PNPM_VERSION,
    PROVISION,
    STATE_DIR,
    ProvisionConfig,
)
from do_vm.render_host import render_provision_script
from do_vm.render_toolchain import render_toolchain_install


def _host_tool(name: str) -> tuple[str, str]:
    """The real binary `name` resolves to on PATH, and its `--version` line."""
    path = shutil.which(name)
    if path is None:
        raise AssertionError(
            f"`{name}` is not on PATH.\nnext: install {name} and re-run"
        )
    version = subprocess.run(
        [path, "--version"], capture_output=True, text=True, check=True
    ).stdout.strip()
    return os.path.realpath(path), version


class ToolchainPinTests(HarnessCase):
    def test_the_pins_are_the_agreed_versions_and_a_real_digest(self):
        assert NODE_VERSION == "22.20.0"
        assert PNPM_VERSION == "12.25.1"
        assert len(NODE_LINUX_X64_SHA256) == 64
        assert set(NODE_LINUX_X64_SHA256) <= set("0123456789abcdef")
        assert NODE_URL == (
            "https://nodejs.org/dist/v22.20.0/node-v22.20.0-linux-x64.tar.xz"
        )

    def test_the_step_renders_every_pin_and_checks_the_digest(self):
        script = render_toolchain_install()
        for needle in (
            f"v{NODE_VERSION}",
            NODE_LINUX_X64_SHA256,
            PNPM_VERSION,
            NODE_URL,
            "sha256sum",
            "digest mismatch",
            "next:",
        ):
            assert needle in script, f"the step must render `{needle}`"

    def test_the_suite_user_parity_check_is_guarded_by_the_account(self):
        # The parity check runs `node`/`pnpm` as the suite user, which needs that account and root;
        # the guard keeps it from running on a host without the account. The sync step exercises it.
        script = render_toolchain_install()
        guard = script.index(f"id -u {PROVISION.remote_user} ")
        check = script.index("runuser -u")
        assert guard < check, "the parity check must sit under the account guard"
        assert script.index("exit 1", check) > check

    def test_the_step_never_touches_the_store(self):
        script = render_toolchain_install()
        assert STATE_DIR not in script
        assert ".slipfork-store" not in script

    def test_the_gate_runs_before_any_download(self):
        script = render_toolchain_install()
        gate = script.index("slipfork_toolchain_current() {")
        assert gate < script.index("curl "), (
            "a present toolchain must skip the download"
        )
        assert script.index("curl ") < script.index("tar -xJf")
        assert script.index("sha256sum") < script.index("tar -xJf"), (
            "the digest is verified before anything is unpacked"
        )

    def test_the_step_is_valid_bash_and_provisioning_runs_it(self):
        script = render_toolchain_install()
        result = subprocess.run(
            ["bash", "-n"], input=script, text=True, capture_output=True, check=False
        )
        assert result.returncode == 0, result.stderr
        assert "slipfork_toolchain_current" in render_provision_script(PROVISION)


class ToolchainRunTests(HarnessCase):
    def test_a_digest_mismatch_fails_closed_before_anything_is_unpacked(self):
        payload = self.tmp_path / "node.tar.xz"
        payload.write_bytes(b"not the pinned tarball\n")
        prefix = self.tmp_path / "prefix"
        config = ProvisionConfig(
            node_url=payload.as_uri(),
            node_sha256="0" * 64,
            toolchain_prefix=str(prefix),
        )
        result = run_bash(render_toolchain_install(config), self.tmp_path / "bin")
        assert result.returncode != 0, result.stdout
        assert "digest mismatch" in result.stderr, result.stderr
        assert "next:" in result.stderr, result.stderr
        assert not (prefix / "bin" / "node").exists(), "nothing may be unpacked"

    def test_a_present_pin_is_a_noop_that_downloads_nothing(self):
        node_path, node_version = _host_tool("node")
        pnpm_path, pnpm_version = _host_tool("pnpm")
        prefix = self.tmp_path / "prefix"
        (prefix / "bin").mkdir(parents=True)
        (prefix / "bin" / "node").symlink_to(node_path)
        (prefix / "bin" / "pnpm").symlink_to(pnpm_path)
        # A user that cannot exist keeps the suite-user parity block out of this test, so the
        # outcome depends only on the two pins, never on the host's accounts.
        config = ProvisionConfig(
            node_version=node_version.removeprefix("v"),
            pnpm_version=pnpm_version,
            node_url=(self.tmp_path / "absent.tar.xz").as_uri(),
            node_sha256="0" * 64,
            toolchain_prefix=str(prefix),
            remote_user=f"nouser-{os.getpid()}",
        )
        # The download URL does not exist and its digest is wrong: a rerun that touched either
        # would fail, so a zero exit proves the gate answered `already installed` first.
        result = run_bash(render_toolchain_install(config), self.tmp_path / "bin")
        assert result.returncode == 0, result.stderr
        assert "already installed" in result.stdout, result.stdout
        assert "digest" not in result.stderr and "download" not in result.stderr
        assert (prefix / "bin" / "node").is_symlink()
        assert (prefix / "bin" / "pnpm").is_symlink()
        assert sorted(p.name for p in (prefix / "bin").iterdir()) == ["node", "pnpm"]
