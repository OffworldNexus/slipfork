"""Cloud-init and provision rendering: volume discovery and signature, automount, keys, secrets."""

from __future__ import annotations

import subprocess

from do_vm_support import HarnessCase, MIB, NONZERO_IN_MIB_1_TO_8, ZERO_8MIB, _mkfs_calls, _run_signature_step, run_bash
from bin_scripts import _write_executable
from do_vm.config import CACHE_SYMLINK, CACHE_TARGET, MARKER, PACKAGES, ProvisionConfig, RUSTUP_INIT_SHA256
from do_vm.identity import default_identity_path
from do_vm.render_host import cloud_init, render_install_authorized_keys, render_login_banner, render_product_install, render_provision_script
from do_vm.render_lab import render_demo_seed, render_store_reset
from do_vm.render_volume import render_automount_teardown, render_volume_discovery, render_volume_signature_step


class ProvisionTests(HarnessCase):
    def test_provision_script_is_valid_bash(self):
        for renderer in (
            render_provision_script,
            render_volume_discovery,
            render_automount_teardown,
            render_volume_signature_step,
            render_install_authorized_keys,
            render_product_install,
            render_store_reset,
            render_demo_seed,
            render_login_banner,
        ):
            result = subprocess.run(
                ["bash", "-n"],
                input=renderer(),
                text=True,
                capture_output=True,
                check=False,
            )
            assert result.returncode == 0, result.stderr

    def test_volume_discovery_selects_the_disk_and_ignores_partitions(self):
        tmp_path = self.tmp_path
        volumes = tmp_path / "volumes"
        volumes.mkdir()
        disk = volumes / "scsi-0DO_Volume_slipfork-dev-vm"
        disk.write_text("", encoding="utf-8")
        (volumes / "scsi-0DO_Volume_slipfork-dev-vm-part1").write_text(
            "", encoding="utf-8"
        )
        (volumes / "scsi-0DO_Volume_slipfork-dev-vm-part9").write_text(
            "", encoding="utf-8"
        )
        config = ProvisionConfig(
            volume_glob=str(volumes / "scsi-0DO_Volume_*"),
            device_wait_attempts=1,
            device_wait_seconds=0,
        )
        script = (
            render_volume_discovery(config)
            + '\nprintf "%s" "$volume_device"\n'
        )
        selected = run_bash(script, tmp_path / "bin")
        assert selected.returncode == 0, selected.stderr
        assert selected.stdout == str(disk)

        (volumes / "scsi-0DO_Volume_other").write_text("", encoding="utf-8")
        ambiguous = run_bash(script, tmp_path / "bin")
        assert ambiguous.returncode == 1
        assert "exactly one attached DO volume disk" in ambiguous.stderr
        assert "scsi-0DO_Volume_other" in ambiguous.stderr

    def test_cloud_init_embeds_provision_script_verbatim(self):
        script = render_provision_script()
        cloud = cloud_init()
        dedented = "\n".join(line[6:] for line in cloud.splitlines()[5:])
        assert dedented.rstrip("\n") == script.rstrip("\n")
        assert "mkfs.btrfs" in cloud
        assert MARKER in cloud

    def test_cloud_init_carries_the_format_decision(self):
        assert "_format_allowed=0" in cloud_init()
        assert "_format_allowed=1" in cloud_init(
            ProvisionConfig(allow_format=True)
        )

    def test_volume_signature_step_branches_on_blkid(self):
        tmp_path = self.tmp_path
        cases = [
            (
                {"SCRIPT_BLKID_RC": "0", "SCRIPT_BLKID_TYPE": "btrfs"},
                b"",
                False,
                0,
                [],
                False,
            ),
            (
                {"SCRIPT_BLKID_RC": "0", "SCRIPT_BLKID_TYPE": "ext4"},
                b"",
                True,
                1,
                ["ext4", "refusing to format"],
                False,
            ),
            (
                {"SCRIPT_BLKID_RC": "0", "SCRIPT_BLKID_TYPE": ""},
                b"",
                True,
                1,
                ["no filesystem type"],
                False,
            ),
            (
                {"SCRIPT_BLKID_RC": "2", "SCRIPT_BLKID_TYPE": ""},
                b"\0" * MIB,
                False,
                1,
                ["blank volume detected; re-run with --format-blank"],
                False,
            ),
            (
                {"SCRIPT_BLKID_RC": "2", "SCRIPT_BLKID_TYPE": ""},
                ZERO_8MIB,
                True,
                0,
                [],
                True,
            ),
            (
                {"SCRIPT_BLKID_RC": "2", "SCRIPT_BLKID_TYPE": ""},
                NONZERO_IN_MIB_1_TO_8,
                True,
                1,
                ["non-zero data in its first 8 MiB"],
                False,
            ),
            (
                {
                    "SCRIPT_BLKID_RC": "2",
                    "SCRIPT_BLKID_TYPE": "",
                    "SCRIPT_WIPEFS_OUT": "0x83 ext4",
                },
                ZERO_8MIB,
                True,
                1,
                ["wipefs", "signatures"],
                False,
            ),
            (
                {
                    "SCRIPT_BLKID_RC": "2",
                    "SCRIPT_BLKID_TYPE": "",
                    "SCRIPT_DD_RC": "1",
                    "SCRIPT_DD_STDERR": "Input/output error",
                },
                ZERO_8MIB,
                True,
                1,
                ["first 8 MiB", "rc 1", "Input/output error"],
                False,
            ),
            (
                {"SCRIPT_BLKID_RC": "4", "SCRIPT_BLKID_ERR": "blkid: probe failed"},
                b"",
                True,
                1,
                ["blkid failed", "rc 4", "probe failed"],
                False,
            ),
            (
                {"SCRIPT_BLKID_RC": "8", "SCRIPT_BLKID_ERR": "ambivalent"},
                b"",
                True,
                1,
                ["blkid failed", "rc 8", "ambivalent"],
                False,
            ),
            (
                {
                    "SCRIPT_BLKID_RC": "0",
                    "SCRIPT_BLKID_TYPE": "btrfs",
                    "SCRIPT_BLKID_UUID_RC": "2",
                },
                b"",
                False,
                1,
                ["could not read the filesystem UUID"],
                False,
            ),
        ]
        for index, case in enumerate(cases):
            env, device_bytes, allow_format, expected_code, needles, formats = case
            with self.subTest(env=env):
                tmp_path = self.tmp_path / f"case{index}"
                tmp_path.mkdir()
                device = tmp_path / "device"
                device.write_bytes(device_bytes)
                result = _run_signature_step(
                    tmp_path, device, env, allow_format=allow_format
                )
                assert result.returncode == expected_code, result.stderr
                for needle in needles:
                    assert needle in result.stderr
                formats_called = _mkfs_calls(tmp_path)
                assert bool(formats_called) is formats
                if formats:
                    assert len(formats_called) == 1
                    assert "-f -L slipfork" in formats_called[0]
                    assert "blank volume evidence" in result.stdout
                    assert "first 8 MiB=all zero" in result.stdout

    def test_automount_teardown_is_conditional_and_fails_closed(self):
        tmp_path = self.tmp_path
        bin_dir = tmp_path / "scriptbin"
        bin_dir.mkdir()
        log = tmp_path / "commands.log"
        _write_executable(
            bin_dir / "systemctl",
            """#!/bin/sh
        printf 'systemctl %s\\n' "$*" >> "$SCRIPT_COMMAND_LOG"
        case "$*" in
          *list-units*)
        if [ -n "${SCRIPT_SYSTEMCTL_STDERR:-}" ]; then
          printf '%s\\n' "$SCRIPT_SYSTEMCTL_STDERR" >&2
        fi
        if [ "${SCRIPT_SYSTEMCTL_EXIT:-0}" != "0" ]; then
          exit "$SCRIPT_SYSTEMCTL_EXIT"
        fi
        if [ "${SCRIPT_UNIT:-}" = "1" ]; then
          printf 'mnt-volume_abc.mount loaded active mounted /mnt/volume_abc\\n'
        fi ;;
        esac
        exit 0
        """,
        )
        _write_executable(
            bin_dir / "findmnt",
            """#!/bin/sh
        printf 'findmnt %s\\n' "$*" >> "$SCRIPT_COMMAND_LOG"
        if [ "${SCRIPT_MOUNTED:-}" = "1" ]; then
          printf '/mnt/volume_abc\\n'
          exit 0
        fi
        exit 1
        """,
        )
        _write_executable(
            bin_dir / "umount",
            '#!/bin/sh\nprintf \'umount %s\\n\' "$*" >> "$SCRIPT_COMMAND_LOG"\n',
        )
        _write_executable(
            bin_dir / "udevadm",
            '#!/bin/sh\nprintf \'udevadm %s\\n\' "$*" >> "$SCRIPT_COMMAND_LOG"\n',
        )

        units = tmp_path / "units"
        units.mkdir()
        (units / "mnt-volume_abc.mount").write_text("unit\n", encoding="utf-8")
        fstab = tmp_path / "fstab"
        fstab.write_text(
            "/dev/sdc1 /mnt/other ext4 defaults 0 0\n/dev/sdb1 /data ext4 defaults 0 0\n",
            encoding="utf-8",
        )
        rule = tmp_path / "99-digitalocean-automount.rules"
        rule.write_text("rule\n", encoding="utf-8")
        config = ProvisionConfig(
            fstab=str(fstab), udev_rule=str(rule), unit_dirs=(str(units),)
        )
        script = (
            "volume_device=/dev/disk/by-id/scsi-0DO_Volume_abc\n"
            + render_automount_teardown(config)
        )

        blank = run_bash(script, bin_dir, SCRIPT_COMMAND_LOG=str(log))
        assert blank.returncode == 0, blank.stderr
        commands = log.read_text(encoding="utf-8")
        assert "systemctl disable --now" not in commands
        assert "umount" not in commands
        assert fstab.read_text(encoding="utf-8").count("/mnt/other") == 1

        fstab.write_text(
            "/dev/disk/by-id/scsi-0DO_Volume_abc /mnt/volume_abc ext4 defaults 0 0\n"
            "/dev/sdb1 /data ext4 defaults 0 0\n",
            encoding="utf-8",
        )
        preformatted = run_bash(
            script,
            bin_dir,
            SCRIPT_COMMAND_LOG=str(log),
            SCRIPT_UNIT="1",
            SCRIPT_MOUNTED="1",
        )
        assert preformatted.returncode == 0, preformatted.stderr
        commands = log.read_text(encoding="utf-8")
        assert "systemctl disable --now mnt-volume_abc.mount" in commands
        assert "umount /mnt/volume_abc" in commands
        assert "udevadm control --reload-rules" in commands
        assert not rule.exists()
        assert not (units / "mnt-volume_abc.mount").exists()
        remaining = fstab.read_text(encoding="utf-8")
        assert "/mnt/volume_abc" not in remaining
        assert "/data" in remaining

        failed = run_bash(
            script,
            bin_dir,
            SCRIPT_COMMAND_LOG=str(log),
            SCRIPT_SYSTEMCTL_EXIT="1",
            SCRIPT_SYSTEMCTL_STDERR="systemctl is broken",
        )
        assert failed.returncode == 1
        assert "systemctl list-units failed" in failed.stderr
        assert "systemctl is broken" in failed.stderr

    def test_provision_script_installs_no_host_crun_and_keeps_git(self):
        script = render_provision_script()
        assert "crun" not in PACKAGES.split()
        install = next(
            line for line in script.splitlines() if "apt-get install" in line
        )
        assert "crun" not in install.split()
        assert ".slipfork/bin/crun}" not in script
        assert "profile slipfork" not in script
        assert "apparmor_parser -r" not in script
        assert "zfs" not in script.lower()
        assert "docker.io" not in script
        assert "systemctl enable --now docker" not in script
        assert "docker buildx" not in script
        assert "btrfs-progs" in script
        assert "git" in script
        assert RUSTUP_INIT_SHA256 in script
        assert '_rustup_init="$_rustup_dir/rustup-init"' in script
        assert "user_subvol_rm_allowed,noatime" in script
        assert "9123683e" in script
        assert "_format_allowed=0" in script

    def test_provisioning_clears_the_apparmor_userns_restriction(self):
        script = render_provision_script()
        assert "/etc/sysctl.d/99-slipfork-userns.conf" in script
        assert "kernel.apparmor_restrict_unprivileged_userns=0" in script
        assert "sysctl -w kernel.apparmor_restrict_unprivileged_userns=0" in script
        assert (
            "runuser -u slipfork -- unshare --user --map-current-user --keep-caps --net -- true"
            in script
        ), "provisioning must prove keep-caps userns creation"
        assert "unprivileged user namespaces are denied" in script

    def test_install_authorized_keys_targets_both_users(self):
        script = render_install_authorized_keys()
        assert (
            "set -- root /root/.ssh/authorized_keys slipfork "
            "/home/slipfork/.ssh/authorized_keys" in script
        )
        assert 'while [ "$#" -gt 0 ]' in script
        assert "sort -u" in script
        assert script.count("authorized_keys") >= 3

    def test_secrets_and_private_key_never_logged(self):
        harness = self.harness
        owner = harness.key_file()
        (harness.root / ".env").write_text("SECRET_SENTINEL=1\n", encoding="utf-8")
        result = harness.run("up", "--yes", "--authorized-key", str(owner))
        assert result.code == 0, result.stderr
        private_key = default_identity_path().read_text(encoding="utf-8")
        haystacks = [
            result.stdout,
            result.stderr,
            harness.doctl_log.read_text(encoding="utf-8"),
            harness.ssh_log.read_text(encoding="utf-8"),
            (harness.state / "user-data.txt").read_text(encoding="utf-8"),
        ]
        for haystack in haystacks:
            assert private_key.strip() not in haystack
            assert "SECRET_SENTINEL" not in haystack

    def test_provisioning_links_the_cache_tree_at_the_volume(self):
        script = render_provision_script()
        assert f"ln -s {CACHE_TARGET} {CACHE_SYMLINK}" in script
        assert f"readlink {CACHE_SYMLINK}" in script
        assert f"stat -f -c %t {CACHE_SYMLINK}" in script
        assert "is a real directory" in script

    def test_no_getent_or_password_step_anywhere(self):
        for renderer in (
            render_provision_script,
            render_install_authorized_keys,
            render_product_install,
            render_demo_seed,
            render_login_banner,
        ):
            text = renderer()
            assert "getent" not in text, renderer.__name__
            assert "passwd" not in text.lower(), renderer.__name__


if __name__ == "__main__":
    unittest.main()
