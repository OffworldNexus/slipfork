"""Product build and install: cargo-metadata binaries, daemon-install handover, fail-closed checks."""

from __future__ import annotations

import json

from do_vm_support import (
    HarnessCase,
    _demo_config,
    _droplet_state,
    _lines,
    _product_binaries_tree,
    _run_step,
)
from bin_scripts import (
    SCRIPT_SLIPFORK,
    SCRIPT_SLIPFORK_DAEMON_FAILS,
    SCRIPT_SLIPFORK_NO_DAEMON,
    script_bin,
    _write_executable,
)
from do_vm.config import BUILD_PROFILE, HarnessError, PRODUCT_BINARIES
from do_vm.product import parse_product_binaries, product_build_command
from do_vm.render_host import render_product_install


class ProductTests(HarnessCase):
    def test_product_install_hands_port_80_to_daemon_install(self):
        script = render_product_install()
        for binary in PRODUCT_BINARIES:
            assert f'target/{BUILD_PROFILE}/"$_binary"' in script
        assert f"for _binary in {' '.join(PRODUCT_BINARIES)}; do" in script
        assert 'if ! cmp -s "$_source"' in script
        assert "/usr/local/bin/slipfork daemon install --ingress" in script
        assert (
            'SUDO_UID="$_slipfork_uid" SUDO_GID="$(id -g slipfork)" '
            "/usr/local/bin/slipfork daemon install --ingress"
        ) in script
        assert "loginctl enable-linger slipfork" in script
        assert "systemctl --user enable --now slipfork" in script
        assert (
            "/usr/local/bin/slipfork daemon install --help >/dev/null 2>&1"
        ) in script
        assert "this build has no `daemon` mode yet" in script
        assert "systemctl is-active slipfork-ingress.socket" in script
        assert "systemctl --user is-active slipfork" in script
        assert '!= "active"' in script
        assert "aa-status" in script
        assert "runuser -u slipfork -- unshare --user" in script
        assert "|| true" not in script

    def test_product_build_is_derived_from_cargo_metadata(self):
        metadata = json.dumps(
            {
                "packages": [
                    {
                        "name": "slipfork",
                        "targets": [
                            {"name": "slipfork", "kind": ["bin"]},
                            {"name": "slipfork", "kind": ["test"]},
                        ],
                    },
                    {
                        "name": "slipfork-world",
                        "targets": [{"name": "slipfork-world-init", "kind": ["bin"]}],
                    },
                    {
                        "name": "slipfork-ingress",
                        "targets": [{"name": "not-a-product-bin", "kind": ["bin"]}],
                    },
                ]
            }
        )
        binaries = parse_product_binaries(metadata)
        assert binaries == ["slipfork", "slipfork-world-init"]
        assert set(binaries) == set(PRODUCT_BINARIES)
        assert product_build_command(binaries, "debug") == (
            "cargo build -p slipfork -p slipfork-world "
            "--bin slipfork --bin slipfork-world-init"
        )
        assert product_build_command(binaries, "release").startswith(
            "cargo build --release -p slipfork -p slipfork-world "
        )
        for broken, message in (
            ("", "did not emit JSON"),
            ("{}", "no `packages` list"),
            (
                json.dumps({"packages": [{"name": "slipfork", "targets": []}]}),
                "no binary targets",
            ),
        ):
            with self.assertRaisesRegex(HarnessError, message):
                parse_product_binaries(broken)
        with self.assertRaisesRegex(HarnessError, "unsupported product build profile"):
            product_build_command(binaries, "bench")

    def test_sync_fails_closed_when_cargo_metadata_disagrees(self):
        harness = self.harness
        harness.write_state("droplet.json", _droplet_state())
        harness.materialize_identity()
        (harness.root / "README.md").write_text("hello\n", encoding="utf-8")
        drifted = json.dumps(
            {
                "packages": [
                    {
                        "name": "slipfork",
                        "targets": [
                            {"name": "slipfork", "kind": ["bin"]},
                        ],
                    }
                ]
            }
        )
        result = harness.run("sync", env={"SCRIPT_METADATA_JSON": drifted})
        assert result.code == 2
        assert "cargo metadata disagrees with the shipped binary set" in result.stderr
        assert "slipfork-world-init" in result.stderr
        assert not (harness.state / "builds.log").exists()

    def test_product_install_copies_verifies_and_reruns_without_writes(self):
        tmp_path = self.tmp_path
        installed = tmp_path / "usr-local-bin"
        installed.mkdir()
        config = _demo_config(tmp_path, install_bin_dir=str(installed))
        sources = _product_binaries_tree(config)
        _write_executable(sources / "slipfork", SCRIPT_SLIPFORK)
        bin_dir = script_bin(tmp_path)

        rendered = render_product_install(config)
        assert f"{tmp_path / 'run-user'}/" in rendered
        assert "/run/user" not in rendered
        first = _run_step(rendered, bin_dir, tmp_path)
        assert first.returncode == 0, first.stderr
        commands = _lines(tmp_path / "commands.log")
        installs = [entry for entry in commands if entry.startswith("install ")]
        assert len(installs) == len(PRODUCT_BINARIES)
        for entry in installs:
            assert "-m 0755" in entry
        assert "slipfork daemon install --help" in commands
        assert "slipfork daemon install" in commands
        assert "slipfork daemon install --ingress" in commands
        assert any(entry.startswith("loginctl enable-linger") for entry in commands)
        assert any(entry.startswith("unshare --user") for entry in commands)
        for binary in PRODUCT_BINARIES:
            assert (installed / binary).is_file()

        (tmp_path / "commands.log").write_text("", encoding="utf-8")
        second = _run_step(render_product_install(config), bin_dir, tmp_path)
        assert second.returncode == 0, second.stderr
        commands = _lines(tmp_path / "commands.log")
        assert [entry for entry in commands if entry.startswith("install ")] == []
        assert "slipfork daemon install --ingress" in commands

    def test_product_install_fails_closed_without_the_binaries(self):
        tmp_path = self.tmp_path
        config = _demo_config(tmp_path)
        bin_dir = script_bin(tmp_path)
        result = _run_step(render_product_install(config), bin_dir, tmp_path)
        assert result.returncode == 1
        assert "tools/do_vm.py test" in result.stderr
        assert "target/debug/slipfork" in result.stderr
        assert not (tmp_path / "commands.log").exists()

    def test_product_install_fails_closed_when_the_socket_is_not_active(self):
        tmp_path = self.tmp_path
        installed = tmp_path / "usr-local-bin"
        installed.mkdir()
        config = _demo_config(tmp_path, install_bin_dir=str(installed))
        _product_binaries_tree(config)
        bin_dir = script_bin(tmp_path)
        result = _run_step(
            render_product_install(config),
            bin_dir,
            tmp_path,
            SCRIPT_SYSTEMCTL_STATE="inactive",
        )
        assert result.returncode == 1
        assert "not active" in result.stderr
        assert "inactive" in result.stderr

    def test_product_install_fails_closed_when_the_profile_is_not_loaded(self):
        tmp_path = self.tmp_path
        installed = tmp_path / "usr-local-bin"
        installed.mkdir()
        config = _demo_config(tmp_path, install_bin_dir=str(installed))
        _product_binaries_tree(config)
        bin_dir = script_bin(tmp_path)
        result = _run_step(
            render_product_install(config),
            bin_dir,
            tmp_path,
            SCRIPT_AA_STATUS_FAIL="1",
        )
        assert result.returncode == 1
        assert "aa-status failed" in result.stderr

    def test_product_install_skips_socket_activation_without_a_daemon_verb(self):
        tmp_path = self.tmp_path
        installed = tmp_path / "usr-local-bin"
        installed.mkdir()
        config = _demo_config(tmp_path, install_bin_dir=str(installed))
        sources = _product_binaries_tree(config)
        _write_executable(sources / "slipfork", SCRIPT_SLIPFORK_NO_DAEMON)
        bin_dir = script_bin(tmp_path)
        result = _run_step(
            render_product_install(config),
            bin_dir,
            tmp_path,
        )
        assert result.returncode == 0, result.stderr
        assert (
            "product install: this build has no `daemon` mode yet; "
            "skipping :80 socket activation" in result.stderr
        )
        commands = _lines(tmp_path / "commands.log")
        assert not any("--user" in entry for entry in commands)
        assert not any(entry.startswith("systemctl") for entry in commands)
        assert not any(entry.startswith("aa-status") for entry in commands)
        for binary in PRODUCT_BINARIES:
            assert (installed / binary).is_file()

    def test_product_install_propagates_a_real_daemon_install_failure(self):
        tmp_path = self.tmp_path
        installed = tmp_path / "usr-local-bin"
        installed.mkdir()
        config = _demo_config(tmp_path, install_bin_dir=str(installed))
        sources = _product_binaries_tree(config)
        _write_executable(sources / "slipfork", SCRIPT_SLIPFORK_DAEMON_FAILS)
        bin_dir = script_bin(tmp_path)
        result = _run_step(
            render_product_install(config),
            bin_dir,
            tmp_path,
        )
        assert result.returncode == 2
        assert "skipping :80" not in result.stderr


if __name__ == "__main__":
    unittest.main()
