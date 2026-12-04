"""`do_vm.py sync`: env refusal, tar staging, demo seed, login banner, install step."""

from __future__ import annotations

import re
from dataclasses import replace
from pathlib import Path

from do_vm_support import HarnessCase, _demo_config, _droplet_state, _git_demo, _only, _run_step
from bin_scripts import script_bin
from do_vm.config import DEMO_GIT_EMAIL, DEMO_GIT_NAME, DEMO_STAMP, DEMO_TEMPLATE, LOGIN_BANNER, REMOTE_DEMO, REMOTE_TREE
from do_vm.render_host import render_login_banner, render_provision_script
from do_vm.render_lab import render_demo_seed


class SyncTests(HarnessCase):
    def test_sync_refuses_env_files_before_any_ssh(self):
        harness = self.harness
        harness.write_state("droplet.json", _droplet_state())
        harness.materialize_identity()
        (harness.root / ".env").write_text("SECRET=1\n", encoding="utf-8")
        result = harness.run("sync")
        assert result.code == 2
        assert "refusing to sync secret environment file(s)" in result.stderr
        assert harness.ssh_calls() == []

    def test_sync_tar_pipes_working_tree_into_staging(self):
        harness = self.harness
        harness.write_state("droplet.json", _droplet_state())
        harness.materialize_identity()
        (harness.root / ".env.example").write_text("SECRET=\n", encoding="utf-8")
        (harness.root / "README.md").write_text("hello\n", encoding="utf-8")
        result = harness.run("sync")
        assert result.code == 0, result.stderr
        calls = harness.ssh_calls()
        assert any("rm -rf /home/slipfork/.sync" in call for call in calls)
        assert any("tar -x -C /home/slipfork/.sync" in call for call in calls)
        assert any(
            "chown -R slipfork:slipfork /home/slipfork/slipfork" in call
            for call in calls
        )
        extracted = harness.state / "remote"
        assert (extracted / "README.md").read_text(encoding="utf-8") == "hello\n"
        assert (extracted / ".env.example").is_file()
        assert "synced 2 file(s)" in result.stdout

    def test_demo_seed_refreshes_the_template_and_commits_cleanly(self):
        tmp_path = self.tmp_path
        config = _demo_config(tmp_path)
        demo = Path(config.remote_demo)
        template = Path(config.remote_tree) / DEMO_TEMPLATE
        bin_dir = script_bin(tmp_path)

        seeded = _run_step(render_demo_seed(config), bin_dir, tmp_path)
        assert seeded.returncode == 0, seeded.stderr
        assert "synced" in seeded.stdout
        assert (demo / "snow.yml").is_file()
        assert (demo / "slipfork.toml").read_text(
            encoding="utf-8"
        ) == 'project = "demo"\n'
        stamp = demo / ".git" / DEMO_STAMP
        assert stamp.is_file()
        assert _git_demo(demo, "log", "--oneline").count("\n") == 1
        assert _git_demo(demo, "config", "user.name").strip() == DEMO_GIT_NAME
        assert (
            _git_demo(demo, "config", "user.email").strip() == DEMO_GIT_EMAIL
        )
        assert _git_demo(demo, "status", "--porcelain") == ""
        identity = f"{DEMO_GIT_NAME} <{DEMO_GIT_EMAIL}>"
        assert _git_demo(
            demo, "log", "-1", "--format=%an <%ae>%n%cn <%ce>"
        ).splitlines() == [
            identity,
            identity,
        ]

        # Ignored runtime state survives a refresh and never enters the commit.
        (demo / ".pnpm-store").mkdir()
        (demo / ".pnpm-store" / "index.json").write_text("{}", encoding="utf-8")
        (demo / "README.md").write_text("owner edit\n", encoding="utf-8")
        (template / "README.md").write_text("template v2\n", encoding="utf-8")

        again = _run_step(render_demo_seed(config), bin_dir, tmp_path)
        assert again.returncode == 0, again.stderr
        assert "synced" in again.stdout
        assert (demo / "README.md").read_text(encoding="utf-8") == "template v2\n"
        assert (demo / ".pnpm-store" / "index.json").is_file()
        assert ".pnpm-store" not in _git_demo(demo, "ls-files")
        assert _git_demo(demo, "log", "-1", "--format=%s").startswith("sync ")
        assert _git_demo(demo, "log", "--oneline").count("\n") == 2
        assert _git_demo(demo, "status", "--porcelain") == ""
        assert (
            _git_demo(demo, "config", "user.email").strip() == DEMO_GIT_EMAIL
        )

    def test_demo_seed_fails_closed_on_an_unstamped_directory(self):
        tmp_path = self.tmp_path
        config = _demo_config(tmp_path)
        demo = Path(config.remote_demo)
        demo.mkdir()
        (demo / "README.md").write_text("someone's work\n", encoding="utf-8")
        bin_dir = script_bin(tmp_path)
        result = _run_step(render_demo_seed(config), bin_dir, tmp_path)
        assert result.returncode == 1
        assert "move it aside" in result.stderr
        assert DEMO_STAMP in result.stderr
        assert (demo / "README.md").read_text(encoding="utf-8") == "someone's work\n"

    def test_demo_seed_skips_when_the_tree_has_no_template(self):
        tmp_path = self.tmp_path
        config = _demo_config(tmp_path)
        template = Path(config.remote_tree) / DEMO_TEMPLATE
        template.rename(tmp_path / "template-aside")
        result = _run_step(
            render_demo_seed(config), script_bin(tmp_path), tmp_path
        )
        assert result.returncode == 0, result.stderr
        assert "skipped" in result.stdout
        assert not Path(config.remote_demo).exists()

    def test_login_banner_states_the_account_and_the_shipped_verbs(self):
        banner = render_login_banner()
        for needle in (
            "account: slipfork",
            "cd ~/demo",
            "  slipfork\n",
            "  slipfork up\n",
            "  slipfork ps\n",
        ):
            assert needle in banner, banner
        # Guarded, not advertised before it exists: the demo directory and the installed CLI.
        assert f"[ -d {REMOTE_DEMO} ]" in banner
        assert "command -v slipfork" in banner
        script = render_provision_script()
        profile_d = set(re.findall(r"/etc/profile\.d/[\w.-]+", script))
        assert profile_d == {LOGIN_BANNER}
        assert script.count("<<'SLIPFORK_BANNER'") == 1
        assert f"cmp -s {LOGIN_BANNER} " in script

    def test_sync_seeds_the_demo_builds_and_installs_the_product(self):
        harness = self.harness
        harness.write_state("droplet.json", _droplet_state())
        harness.materialize_identity()
        (harness.root / "README.md").write_text("hello\n", encoding="utf-8")
        result = harness.run("sync")
        assert result.code == 0, result.stderr
        calls = harness.ssh_calls()
        replace = next(
            index
            for index, call in enumerate(calls)
            if "chown -R slipfork:slipfork" in call
        )
        demo = calls.index(_only(calls, "bash -s demo-seed"))
        build = calls.index(
            _only(
                calls,
                "cargo build -p slipfork -p slipfork-world --bin slipfork --bin slipfork-world-init",
            )
        )
        install = calls.index(_only(calls, "bash -s product-install"))
        unit = calls.index(_only(calls, "bash -s unit-sync"))
        assert replace < demo < build < install < unit
        assert "synced 1 file(s) to /home/slipfork/slipfork" in result.stdout
        demo_script = (harness.state / "demo-seed.sh").read_text(encoding="utf-8")
        assert DEMO_STAMP in demo_script
        assert f"{REMOTE_TREE}/{DEMO_TEMPLATE}" in demo_script
        install_script = (harness.state / "product-install.sh").read_text(
            encoding="utf-8"
        )
        assert "daemon install --ingress" in install_script

    def test_sync_fails_closed_when_the_product_install_refuses(self):
        harness = self.harness
        harness.write_state("droplet.json", _droplet_state())
        harness.materialize_identity()
        (harness.root / "README.md").write_text("hello\n", encoding="utf-8")
        result = harness.run(
            "sync",
            env={
                "SCRIPT_PRODUCT_INSTALL_EXIT": "3",
                "SCRIPT_PRODUCT_INSTALL_STDERR": "slipfork: reported inactive, not active",
            },
        )
        assert result.code == 2
        assert "product install on 203.0.113.10 failed (3)" in result.stderr
        assert "not active" in result.stderr
        assert "synced" not in result.stdout


if __name__ == "__main__":
    unittest.main()
