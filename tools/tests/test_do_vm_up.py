"""`do_vm.py up`, `status` and `--identity` on script doctl/ssh executables."""

from __future__ import annotations

from pathlib import Path

from do_vm_support import HarnessCase, _deletions, _droplet_state, _only, _volume_state
from do_vm.config import LOGIN_BANNER, MARKER, RUSTUP_INIT_SHA256
from do_vm.identity import default_identity_path, load_identity


class UpTests(HarnessCase):
    def test_help_lists_exactly_the_commands(self):
        harness = self.harness
        # argparse wraps help text to COLUMNS; a wide terminal keeps one command per line.
        result = harness.run("--help", env={"COLUMNS": "200"})
        assert result.code == 0, result.stderr
        commands: set[str] = set()
        in_commands = False
        for line in result.stdout.splitlines():
            if line.strip() == "command":
                in_commands = True
                continue
            if in_commands:
                if not line.strip():
                    break
                # Older argparse puts a long command's help on a deeper-indented next line.
                if not line.startswith("     "):
                    commands.add(line.split()[0])
        assert commands == {
            "up",
            "status",
            "sync",
            "test",
            "suite",
            "ssh",
            "run-synced",
            "down",
            "reap",
        }, f"help listed {sorted(commands)}:\n{result.stdout}"
        assert harness.doctl_calls() == []

    def test_up_help_lists_identity_authorized_key_and_format_blank(self):
        harness = self.harness
        result = harness.run("up", "--help")
        assert result.code == 0, result.stderr
        for flag in (
            "--region",
            "--size",
            "--volume-gb",
            "--yes",
            "--identity",
            "--authorized-key",
            "--format-blank",
        ):
            assert flag in result.stdout
        assert "--ssh-key" not in result.stdout
        assert "additional SSH public key" in result.stdout
        assert "first listed" not in result.stdout
        assert "DESTROYS any data" in result.stdout
        assert "never overrides a detected foreign signature" in result.stdout

        status_help = harness.run("status", "--help")
        assert status_help.code == 0, status_help.stderr
        assert "first listed" in status_help.stdout

    def test_up_creates_volume_then_droplet_with_btrfs_provisioning(self):
        harness = self.harness
        result = harness.run("up", "--yes")
        assert result.code == 0, result.stderr
        calls = harness.doctl_calls()

        volume_create = _only(calls, "compute volume create")
        assert "--region ams3" in volume_create
        assert "--size 100GiB" in volume_create
        assert "--tag slipfork-dev-vm" in volume_create
        assert "--fs-type" not in volume_create
        assert calls.index(volume_create) < next(
            index
            for index, call in enumerate(calls)
            if "compute droplet create" in call
        )

        droplet_create = _only(calls, "compute droplet create")
        assert "--region ams3" in droplet_create
        assert "--size s-4vcpu-8gb" in droplet_create
        assert "--image ubuntu-24-04-x64" in droplet_create
        assert "--volumes vol-123" in droplet_create
        assert "--tag-name slipfork-dev-vm" in droplet_create
        assert "--ssh-keys 902" in droplet_create
        user_data = (harness.state / "user-data.txt").read_text(encoding="utf-8")
        for needle in (
            "mkfs.btrfs",
            "user_subvol_rm_allowed,noatime",
            LOGIN_BANNER,
            RUSTUP_INIT_SHA256,
            MARKER,
            "_format_allowed=1",
        ):
            assert needle in user_data
        assert "docker.io" not in user_data
        assert "systemctl enable --now docker" not in user_data
        assert _deletions(calls) == []
        assert "$58.00/month" in result.stdout
        assert "tools/do_vm.py down --yes" in result.stdout
        assert "identity " in result.stdout

    def test_up_generates_persistent_identity_0600_in_0700_dir(self):
        harness = self.harness
        result = harness.run("up", "--yes")
        assert result.code == 0, result.stderr
        identity = default_identity_path()
        assert identity.is_file()
        assert identity.stat().st_mode & 0o777 == 0o600
        assert identity.parent.stat().st_mode & 0o777 == 0o700
        assert Path(f"{identity}.pub").is_file()
        before = identity.read_bytes()
        again = harness.run("up", "--yes")
        assert again.code == 0, again.stderr
        assert identity.read_bytes() == before
        calls = harness.ssh_calls()
        assert all(f"-i {identity}" in call for call in calls)

    def test_identity_default_ignores_xdg_cache_home(self):
        harness = self.harness
        tmp_path = self.tmp_path
        xdg = tmp_path / "xdg"
        result = harness.run("up", "--yes", env={"XDG_CACHE_HOME": str(xdg)})
        assert result.code == 0, result.stderr
        assert default_identity_path().is_file()
        assert not xdg.exists()

    def test_up_imports_bootstrap_key_when_doctl_cannot_see_it(self):
        harness = self.harness
        result = harness.run("up", "--yes")
        assert result.code == 0, result.stderr
        imported = _only(harness.doctl_calls(), "compute ssh-key import")
        assert "--public-key-file" in imported
        assert "slipfork-" in imported
        assert "--ssh-keys 902" in _only(
            harness.doctl_calls(), "compute droplet create"
        )

    def test_up_fails_closed_when_bootstrap_key_stays_invisible(self):
        harness = self.harness
        result = harness.run(
            "up",
            "--yes",
            env={"SCRIPT_IMPORT_FAIL": "422 SSH Key is already in use on your account"},
        )
        assert result.code == 2
        assert "could not be imported" in result.stderr
        assert "already in use" in result.stderr
        assert "owner-laptop" in result.stderr
        assert not any("create" in call for call in harness.doctl_calls())

    def test_up_fails_closed_when_import_succeeds_but_key_stays_invisible(self):
        harness = self.harness
        result = harness.run("up", "--yes", env={"SCRIPT_IMPORT_INVISIBLE": "1"})
        assert result.code == 2
        assert "reported a successful import" in result.stderr
        assert "not visible after 0 seconds" in result.stderr
        assert not any("create" in call for call in harness.doctl_calls())

    def test_up_installs_authorized_keys_union_for_root_and_slipfork(self):
        harness = self.harness
        tmp_path = self.tmp_path
        extra_identity = tmp_path / "extra" / "id_ed25519"
        load_identity(extra_identity, materialize=True)
        owner = harness.key_file()
        result = harness.run(
            "up",
            "--yes",
            "--identity",
            str(extra_identity),
            "--authorized-key",
            str(owner),
        )
        assert result.code == 0, result.stderr
        bootstrap = Path(f"{default_identity_path()}.pub").read_text()
        extra = Path(f"{extra_identity}.pub").read_text()
        for name in ("root_authorized_keys", "slipfork_authorized_keys"):
            content = (harness.state / name).read_text(encoding="utf-8")
            assert bootstrap.split()[1] in content
            assert extra.split()[1] in content
            assert "owner@example" in content
        script = (harness.state / "install-keys.sh").read_text(encoding="utf-8")
        assert (
            "set -- root /root/.ssh/authorized_keys slipfork "
            "/home/slipfork/.ssh/authorized_keys" in script
        )
        assert 'while [ "$#" -gt 0 ]' in script
        assert "sort -u" in script

    def test_up_reuses_tagged_droplet_and_volume(self):
        harness = self.harness
        harness.existing()
        result = harness.run("up", "--yes")
        assert result.code == 0, result.stderr
        assert "reusing droplet 9001" in result.stdout
        assert "existing tagged droplet/volume win" in result.stdout
        assert not any("create" in call for call in harness.doctl_calls())
        assert not any("volume-action attach" in call for call in harness.doctl_calls())

    def test_up_recreates_droplet_on_same_volume_when_identity_is_rejected(self):
        harness = self.harness
        harness.existing()
        harness.ready_probe("ready_identity_rejected.sh")
        result = harness.run("up", "--yes")
        assert result.code == 0, result.stderr
        assert "recreate droplet 9001" in result.stdout
        calls = harness.doctl_calls()
        detach = _only(calls, "compute volume-action detach")
        assert "vol-123" in detach
        assert "9001" in detach
        delete = _only(calls, "compute droplet delete")
        assert "9001" in delete
        assert calls.index(detach) < calls.index(delete)
        create = _only(calls, "compute droplet create")
        assert "--volumes vol-123" in create
        assert not any("compute volume create" in call for call in calls)
        assert not any("compute volume delete" in call for call in calls)

    def test_up_does_not_recreate_on_host_key_change(self):
        harness = self.harness
        harness.existing()
        harness.ready_probe("ready_host_key_changed.sh")
        result = harness.run("up", "--yes")
        assert result.code == 2
        assert "host-key check failed" in result.stderr
        assert _deletions(harness.doctl_calls()) == []

    def test_up_reconciles_volume_only_by_creating_the_droplet_with_it(self):
        harness = self.harness
        harness.write_state("volume.json", _volume_state())
        result = harness.run("up", "--yes")
        assert result.code == 0, result.stderr
        calls = harness.doctl_calls()
        assert "--volumes vol-123" in _only(calls, "compute droplet create")
        assert not any("compute volume create" in call for call in calls)

    def test_up_format_decision_reaches_cloud_init(self):
        harness = self.harness
        harness.write_state("volume.json", _volume_state())
        without_flag = harness.run("up", "--yes")
        assert without_flag.code == 0, without_flag.stderr
        assert "_format_allowed=0" in (harness.state / "user-data.txt").read_text(
            encoding="utf-8"
        )

        (harness.state / "droplet.json").unlink()
        (harness.state / "created").unlink()
        with_flag = harness.run("up", "--yes", "--format-blank")
        assert with_flag.code == 0, with_flag.stderr
        assert "_format_allowed=1" in (harness.state / "user-data.txt").read_text(
            encoding="utf-8"
        )

    def test_up_reconciles_droplet_only_by_attaching_the_volume(self):
        harness = self.harness
        unattached = _droplet_state()
        del unattached[0]["volume_ids"]
        harness.write_state("droplet.json", unattached)
        result = harness.run("up", "--yes")
        assert result.code == 0, result.stderr
        attach = _only(harness.doctl_calls(), "compute volume-action attach")
        assert "vol-123" in attach
        assert "9001" in attach
        assert not any(
            "compute droplet create" in call for call in harness.doctl_calls()
        )

    def test_up_refuses_non_interactive_without_yes(self):
        harness = self.harness
        result = harness.run("up")
        assert result.code == 2
        assert "non-interactive" in result.stderr
        assert not any("create" in call for call in harness.doctl_calls())
        assert not any("ssh-key import" in call for call in harness.doctl_calls())

    def test_up_rejects_duplicate_tags_and_foreign_region(self):
        harness = self.harness
        harness.write_state("droplet.json", _droplet_state() + _droplet_state())
        duplicate = harness.run("up", "--yes")
        assert duplicate.code == 2
        assert "2 droplets carry tag" in duplicate.stderr

        foreign = _droplet_state()
        foreign[0]["region"] = {"slug": "lon1"}
        harness.write_state("droplet.json", foreign)
        harness.write_state("volume.json", _volume_state())
        result = harness.run("up", "--yes")
        assert result.code == 2
        assert "lon1" in result.stderr and "ams3" in result.stderr
        assert not any("create" in call for call in harness.doctl_calls())

    def test_up_rejects_volume_below_minimum(self):
        harness = self.harness
        result = harness.run("up", "--yes", "--volume-gb", "5")
        assert result.code == 2
        assert "at least 10" in result.stderr

    def test_up_fails_closed_when_size_price_is_missing(self):
        harness = self.harness
        result = harness.run("up", "--yes", env={"SCRIPT_SIZE_PRICE_NULL": "1"})
        assert result.code == 2
        assert "no monthly price" in result.stderr
        assert not any("create" in call for call in harness.doctl_calls())

    def test_up_cloud_init_timeout_prints_logs_and_deletes_nothing(self):
        harness = self.harness
        harness.existing()
        harness.ready_probe("ready_cloud_init_timeout.sh")
        result = harness.run(
            "up",
            "--yes",
            env={
                "SCRIPT_CLOUD_INIT_RUNNING": "1",
            },
        )
        assert result.code == 2
        assert "did not finish" in result.stderr
        assert "cloud-init boom" in result.stderr
        assert "cloud-init-output.log" in result.stderr
        assert _deletions(harness.doctl_calls()) == []

    def test_up_reports_a_provisioning_refusal_not_a_transport_failure(self):
        harness = self.harness
        harness.existing()
        harness.ready_probe("ready_not_yet.sh")
        result = harness.run(
            "up",
            "--yes",
            env={
                "SCRIPT_PROVISION_EXIT": "1",
                "SCRIPT_PROVISION_STDERR": (
                    "slipfork: blank volume detected; re-run with --format-blank after "
                    "confirming it holds no data"
                ),
            },
        )
        assert result.code == 1
        assert "provisioning on 203.0.113.10 failed (1)" in result.stderr
        assert "blank volume detected" in result.stderr
        assert "cannot reach" not in result.stderr

    def test_up_reports_ssh_255_as_a_transport_failure(self):
        harness = self.harness
        harness.existing()
        harness.ready_probe("ready_not_yet.sh")
        result = harness.run(
            "up",
            "--yes",
            env={
                "SCRIPT_PROVISION_EXIT": "255",
                "SCRIPT_PROVISION_STDERR": (
                    "ssh: connect to host 203.0.113.10 port 22: Connection refused"
                ),
            },
        )
        assert result.code == 2
        assert "cannot reach 203.0.113.10 over SSH" in result.stderr
        assert "provisioning on" not in result.stderr

    def test_status_prints_fingerprints_and_fails_closed_when_probe_fails(self):
        harness = self.harness
        harness.existing()
        harness.materialize_identity()
        ok = harness.run("status")
        assert ok.code == 0, ok.stderr
        assert "SHA256:SCRIPTKEY" in ok.stdout
        assert "203.0.113.10" in ok.stdout

        failed = harness.run("status", env={"SCRIPT_FINGERPRINT_EXIT": "1"})
        assert failed.code == 2
        assert "could not read authorized-key fingerprints" in failed.stderr

    def test_status_without_resources_is_clean_and_does_not_ssh(self):
        harness = self.harness
        harness.materialize_identity()
        result = harness.run("status")
        assert result.code == 0, result.stderr
        assert "none (tag slipfork-dev-vm)" in result.stdout
        assert harness.ssh_calls() == []

    def test_status_malformed_droplet_networks_fails_closed(self):
        harness = self.harness
        harness.materialize_identity()
        malformed = _droplet_state()
        malformed[0]["networks"] = {"v4": "not-a-list"}
        harness.write_state("droplet.json", malformed)
        result = harness.run("status")
        assert result.code == 2
        assert "malformed networks.v4" in result.stderr
        assert "Traceback" not in result.stderr
        assert not any("create" in call for call in harness.doctl_calls())

    def test_identity_flag_is_repeatable_and_first_wins(self):
        harness = self.harness
        tmp_path = self.tmp_path
        harness.write_state("droplet.json", _droplet_state())
        first = tmp_path / "first" / "id_ed25519"
        second = tmp_path / "second" / "id_ed25519"
        load_identity(first, materialize=True)
        load_identity(second, materialize=True)
        result = harness.run(
            "status", "--identity", str(first), "--identity", str(second)
        )
        assert result.code == 0, result.stderr
        calls = harness.ssh_calls()
        assert any(f"-i {first}" in call for call in calls)
        assert not any(f"-i {second}" in call for call in calls)

    def test_sync_and_down_reject_identity_flag(self):
        harness = self.harness
        for command in ("sync", "down"):
            result = harness.run(command, "--identity", "a")
            assert result.code == 2, command
            assert "--identity" in result.stderr


if __name__ == "__main__":
    unittest.main()
