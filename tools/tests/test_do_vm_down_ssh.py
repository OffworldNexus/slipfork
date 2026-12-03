"""`do_vm.py down` and `ssh`: volume retention, survivors, owner envelope, no shell=True."""

from __future__ import annotations

import os
import re

from do_vm_support import HarnessCase, _deletions, _droplet_state, do_vm_source


class DownSshTests(HarnessCase):
    def test_down_keeps_volume_by_default_and_requires_yes(self):
        harness = self.harness
        harness.existing()
        identity = harness.materialize_identity()
        refused = harness.run("down")
        assert refused.code == 2
        assert "non-interactive" in refused.stderr
        assert _deletions(harness.doctl_calls()) == []

        confirmed = harness.run("down", "--yes")
        assert confirmed.code == 0, confirmed.stderr
        calls = harness.doctl_calls()
        assert len([call for call in calls if "compute droplet delete" in call]) == 1
        assert not any("compute volume delete" in call for call in calls)
        assert (harness.state / "volume.json").is_file()
        assert identity.is_file()
        assert "destroyed 1 droplet(s) and 0 volume(s)" in confirmed.stdout
        assert "kept 1 tagged volume(s)" in confirmed.stdout
        assert not any("root@" in call for call in harness.ssh_calls())

    def test_down_delete_volume_destroys_droplet_then_volume(self):
        harness = self.harness
        harness.existing()
        confirmed = harness.run("down", "--yes", "--delete-volume")
        assert confirmed.code == 0, confirmed.stderr
        calls = harness.doctl_calls()
        droplet_index = next(
            index
            for index, call in enumerate(calls)
            if "compute droplet delete" in call
        )
        volume_index = next(
            index for index, call in enumerate(calls) if "compute volume delete" in call
        )
        assert droplet_index < volume_index
        assert "9001" in calls[droplet_index]
        assert "vol-123" in calls[volume_index]
        assert not (harness.state / "volume.json").exists()
        assert "destroyed 1 droplet(s) and 1 volume(s)" in confirmed.stdout

    def test_down_reports_survivors(self):
        harness = self.harness
        harness.write_state("droplet.json", _droplet_state())
        result = harness.run("down", "--yes", env={"SCRIPT_DELETE_STUCK": "1"})
        assert result.code == 2
        assert "survived deletion" in result.stderr
        assert "droplet 9001" in result.stderr

    def test_ssh_uses_identity_and_owner_envelope(self):
        harness = self.harness
        monkeypatch = self.monkeypatch
        harness.write_state("droplet.json", _droplet_state())
        identity = harness.materialize_identity()
        recorded: list[list[str]] = []
        monkeypatch.setattr(
            os, "execvp", lambda _file, argv: recorded.append(list(argv))
        )
        result = harness.run("ssh")
        assert result.code == 0, result.stderr
        argv = recorded[0]
        assert argv[0] == "ssh"
        assert f"-i {identity}" in " ".join(argv)
        assert "-t" in argv
        assert "BatchMode=yes" not in argv
        remote = argv[-1]
        assert "HOME=/var/lib/slipfork/root-home" in remote
        assert "TMPDIR=/var/lib/slipfork/root-home/tmp" in remote
        assert "CARGO_HOME=/home/slipfork/.cargo" in remote
        assert "RUSTUP_HOME=/home/slipfork/.rustup" in remote
        assert "exec bash --noprofile --norc" in remote
        assert "command -v slipfork" in remote

    def test_ssh_forwards_remote_command(self):
        harness = self.harness
        monkeypatch = self.monkeypatch
        harness.write_state("droplet.json", _droplet_state())
        harness.materialize_identity()
        recorded: list[list[str]] = []
        monkeypatch.setattr(
            os, "execvp", lambda _file, argv: recorded.append(list(argv))
        )
        result = harness.run(
            "ssh", "--", "findmnt", "-no", "OPTIONS", "/var/lib/slipfork"
        )
        assert result.code == 0, result.stderr
        argv = recorded[0]
        assert "-t" not in argv
        remote = argv[-1]
        assert "findmnt -no OPTIONS /var/lib/slipfork" in remote
        assert "command -v slipfork" not in remote
        assert "exec bash" not in remote
        assert "HOME=/var/lib/slipfork/root-home" in remote

    def test_no_shell_true_anywhere(self):
        """No subprocess runs through a shell: the source never names `shell=`, and `up` reaches
        the real doctl script, whose argv log proves the list-argv path ran."""
        harness = self.harness
        assert not re.search(r"\bshell\s*=", do_vm_source())
        result = harness.run("up", "--yes")
        assert result.code == 0, result.stderr
        assert any("compute droplet create" in call for call in harness.doctl_calls())

if __name__ == "__main__":
    unittest.main()
