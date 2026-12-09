"""Script `doctl`/`ssh` executables and the script system tools the bash renderers run against.

Each script is a real script executed as a process. It logs argv and keeps its state under the
test's temporary directory. Nothing here touches DigitalOcean or a real host."""

from __future__ import annotations

import os
import sys
from pathlib import Path


SCRIPT_DOCTL = (
    "#!"
    + sys.executable
    + """
import json
import os
import sys
from pathlib import Path

state = Path(os.environ["SCRIPT_STATE_DIR"])
with Path(os.environ["SCRIPT_DOCTL_LOG"]).open("a", encoding="utf-8") as log:
    log.write(" ".join(sys.argv[1:]).replace(chr(10), " ") + "\\n")

argv = sys.argv[1:]
if argv[-2:] == ["--output", "json"]:
    argv = argv[:-2]


def load(name, default):
    path = state / name
    if not path.is_file():
        return default
    return json.loads(path.read_text(encoding="utf-8"))


def save(name, value):
    (state / name).write_text(json.dumps(value), encoding="utf-8")


def value_after(flag):
    return argv[argv.index(flag) + 1]


if argv[:3] == ["compute", "ssh-key", "list"]:
    print(json.dumps(load("ssh-keys.json", [])))
elif argv[:3] == ["compute", "ssh-key", "import"]:
    if os.environ.get("SCRIPT_IMPORT_FAIL"):
        print(os.environ["SCRIPT_IMPORT_FAIL"], file=sys.stderr)
        sys.exit(1)
    keys = load("ssh-keys.json", [])
    body = Path(value_after("--public-key-file")).read_text(encoding="utf-8").strip()
    if os.environ.get("SCRIPT_IMPORT_INVISIBLE"):
        print(json.dumps({"id": 999, "name": argv[3], "public_key": body}))
        sys.exit(0)
    keys.append({"id": 900 + len(keys), "name": argv[3], "public_key": body})
    save("ssh-keys.json", keys)
    print(json.dumps(keys[-1]))
elif argv[:3] == ["compute", "region", "list"]:
    print(json.dumps([{"slug": "ams3", "available": True}, {"slug": "lon1", "available": True}]))
elif argv[:3] == ["compute", "size", "list"]:
    price = None if os.environ.get("SCRIPT_SIZE_PRICE_NULL") else 48.0
    print(json.dumps([{"slug": "s-4vcpu-8gb", "vcpus": 4, "memory": 8192, "disk": 160,
                       "price_monthly": price, "regions": ["ams3", "lon1"]}]))
elif argv[:3] == ["compute", "droplet", "list"]:
    print(json.dumps(load("droplet.json", [])))
elif argv[:3] == ["compute", "volume", "list"]:
    print(json.dumps(load("volume.json", [])))
elif argv[:3] == ["compute", "volume", "create"]:
    save("volume.json", [{
        "id": "vol-123",
        "name": "slipfork-dev-vm",
        "region": {"slug": value_after("--region")},
        "size_gigabytes": int(value_after("--size").removesuffix("GiB")),
        "tags": ["slipfork-dev-vm"],
        "droplet_ids": [],
    }])
    print("{}")
elif argv[:3] == ["compute", "droplet", "create"]:
    (state / "user-data.txt").write_text(value_after("--user-data"), encoding="utf-8")
    save("droplet.json", [{
        "id": 9001,
        "name": "slipfork-dev-vm",
        "region": {"slug": value_after("--region")},
        "size": {"slug": value_after("--size")},
        "volume_ids": [value_after("--volumes")],
        "networks": {"v4": [{"type": "public", "ip_address": "203.0.113.10"}]},
    }])
    (state / "created").write_text("1", encoding="utf-8")
    print("{}")
elif argv[:3] == ["compute", "volume-action", "attach"]:
    droplet = load("droplet.json", [])
    volume = load("volume.json", [])
    for item in droplet:
        item["volume_ids"] = [argv[3]]
    for item in volume:
        item["droplet_ids"] = [int(argv[4])]
    save("droplet.json", droplet)
    save("volume.json", volume)
    print("{}")
elif argv[:3] == ["compute", "volume-action", "detach"]:
    droplet = load("droplet.json", [])
    volume = load("volume.json", [])
    for item in droplet:
        item["volume_ids"] = []
    for item in volume:
        item["droplet_ids"] = []
    save("droplet.json", droplet)
    save("volume.json", volume)
    print("{}")
elif argv[:3] == ["compute", "droplet", "delete"]:
    if not os.environ.get("SCRIPT_DELETE_STUCK"):
        (state / "droplet.json").unlink(missing_ok=True)
        (state / "created").unlink(missing_ok=True)
    print("{}")
elif argv[:3] == ["compute", "volume", "delete"]:
    (state / "volume.json").unlink(missing_ok=True)
    print("{}")
else:
    print("script doctl: unhandled argv: " + " ".join(argv), file=sys.stderr)
    sys.exit(9)
"""
)


SCRIPT_SSH = (
    "#!"
    + sys.executable
    + """
import io
import json
import os
import subprocess
import sys
import tarfile
from pathlib import Path

state = Path(os.environ["SCRIPT_STATE_DIR"])
with Path(os.environ["SCRIPT_SSH_LOG"]).open("a", encoding="utf-8") as log:
    log.write(" ".join(sys.argv[1:]).replace(chr(10), " ") + "\\n")

argv = sys.argv[1:]
remote = argv[-1] if argv else ""


def env_int(name, default=0):
    return int(os.environ.get(name, str(default)))


def env(name, default=""):
    return os.environ.get(name, default)


if "for _file in /root/.ssh/authorized_keys" in remote:
    if env_int("SCRIPT_FINGERPRINT_EXIT") != 0:
        print("no such file", file=sys.stderr)
        sys.exit(env_int("SCRIPT_FINGERPRINT_EXIT"))
    print("== /root/.ssh/authorized_keys")
    print("256 SHA256:SCRIPTKEY slipfork-do-vm (ED25519)")
    print("== /home/slipfork/.ssh/authorized_keys")
    print("256 SHA256:SCRIPTKEY slipfork-do-vm (ED25519)")
    sys.exit(0)
if remote.startswith("test -f /var/lib/slipfork/.slipfork-ready"):
    if (state / "created").is_file():
        sys.exit(0)
    # The probe is one real script from tools/tests/suites/, copied in by `Harness.ready_probe`.
    probe = state / "ready-probe.sh"
    sys.exit(subprocess.run(["sh", str(probe)], check=False).returncode if probe.is_file() else 0)
if remote == "cloud-init status":
    print("status: running" if env("SCRIPT_CLOUD_INIT_RUNNING") else "status: done")
    sys.exit(0)
if remote.startswith("test -f /home/slipfork/slipfork/crates/"):
    sys.exit(env_int("SCRIPT_REMOTE_SUITE_EXIT"))
if remote.endswith("cargo --version"):
    if env_int("SCRIPT_CARGO_EXIT") != 0:
        sys.exit(env_int("SCRIPT_CARGO_EXIT"))
    print(env("SCRIPT_CARGO_VERSION", "cargo 1.94.0 (0000000 2026-01-01)"))
    sys.exit(0)
if remote.startswith("bash -s ") and remote != "bash -s":
    label = remote.split(" ", 2)[2]
    (state / f"{label}.sh").write_text(sys.stdin.read(), encoding="utf-8")
    env_label = label.upper().replace("-", "_")
    # A present pin answers `already installed`; a test overrides the stdout to a non-noop answer.
    stdout = "toolchain: node v22.20.0 and pnpm 12.25.1 already installed" if label == "toolchain-noop" else ""
    stdout = env(f"SCRIPT_{env_label}_STDOUT", stdout)
    if stdout:
        print(stdout)
    if env(f"SCRIPT_{env_label}_STDERR"):
        print(env(f"SCRIPT_{env_label}_STDERR"), file=sys.stderr)
    sys.exit(env_int(f"SCRIPT_{env_label}_EXIT"))
if remote == "bash -s":
    (state / "provision.txt").write_text(sys.stdin.read(), encoding="utf-8")
    if env("SCRIPT_PROVISION_STDERR"):
        print(env("SCRIPT_PROVISION_STDERR"), file=sys.stderr)
    sys.exit(env_int("SCRIPT_PROVISION_EXIT"))
if remote.startswith("bash -c ") and "_key_blob" in remote:
    blob = sys.stdin.read()
    (state / "install-keys.sh").write_text(remote, encoding="utf-8")
    for name in ("root_authorized_keys", "slipfork_authorized_keys"):
        path = state / name
        existing = path.read_text(encoding="utf-8") if path.is_file() else ""
        merged = sorted({line for line in (existing + blob).splitlines() if line})
        path.write_text("".join(f"{line}\\n" for line in merged), encoding="utf-8")
    sys.exit(0)
if remote.startswith("tar -x -C "):
    data = sys.stdin.buffer.read()
    destination = state / "remote"
    destination.mkdir(parents=True, exist_ok=True)
    with tarfile.open(fileobj=io.BytesIO(data)) as archive:
        archive.extractall(destination, filter="data")
    sys.exit(0)
if "command -v docker" in remote:
    sys.exit(0 if env("SCRIPT_DOCKER_PRESENT") else 1)
if "cargo metadata --format-version" in remote:
    if env("SCRIPT_METADATA_JSON"):
        print(env("SCRIPT_METADATA_JSON"))
    else:
        print(json.dumps({"packages": [
            {"name": "slipfork", "targets": [
                {"name": "slipfork", "kind": ["bin"]},
                {"name": "slipfork", "kind": ["test"]},
            ]},
            {"name": "slipfork-world", "targets": [
                {"name": "slipfork-world-init", "kind": ["bin"]},
            ]},
            {"name": "slipfork-ingress", "targets": [
                {"name": "unrelated", "kind": ["bin"]},
            ]},
        ]}))
    sys.exit(env_int("SCRIPT_METADATA_EXIT"))
if "cargo build" in remote:
    with (state / "builds.log").open("a", encoding="utf-8") as log:
        log.write(remote + "\\n")
    sys.exit(env_int("SCRIPT_BUILD_EXIT"))
if "cargo test -p " in remote:
    with (state / "suites.log").open("a", encoding="utf-8") as log:
        log.write(remote + "\\n")
    package = remote.split("cargo test -p ", 1)[1].split(" ", 1)[0]
    script = state / "suites" / f"{package}.sh"
    if script.is_file():
        # The suite "runs" as a real shell process; the test decides its exit status by writing it.
        sys.exit(subprocess.run(["sh", str(script)], check=False).returncode)
    sys.exit(0)
if "HOME=/var/lib/slipfork/root-home" in remote and "-t" not in argv:
    # The owner envelope runs for real, so a forwarded command's exit status reaches the caller.
    sys.exit(subprocess.run(["bash", "-c", remote], stdin=subprocess.DEVNULL, check=False).returncode)
sys.exit(0)
"""
)


PUBLIC_KEY = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIPLACEHOLDERKEY owner-laptop\n"


OWNER_KEY = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABgQownerkey owner@example\n"


def _write_executable(path: Path, content: str) -> None:
    path.write_text(content, encoding="utf-8")
    path.chmod(0o755)


SCRIPT_RUNUSER = """#!/bin/sh
# runuser -u <user> -- <command...>
shift 2
[ "$1" = "--" ] && shift
exec "$@"
"""


SCRIPT_SLIPFORK = """#!/bin/sh
echo "slipfork $*" >> "$SCRIPT_COMMAND_LOG"
exit 0
"""


# A build without the `daemon` verb: `daemon` is an unknown argument, so the install step skips :80.
SCRIPT_SLIPFORK_NO_DAEMON = """#!/bin/sh
echo "slipfork $*" >> "$SCRIPT_COMMAND_LOG"
if [ "$1" = daemon ]; then
  echo "error: unknown argument 'daemon'" >&2
  exit 2
fi
exit 0
"""


# A `daemon install` that fails: the install step must propagate its exit status.
SCRIPT_SLIPFORK_DAEMON_FAILS = """#!/bin/sh
echo "slipfork $*" >> "$SCRIPT_COMMAND_LOG"
if [ "$*" = "daemon install" ]; then
  echo "error: the daemon refused to install" >&2
  exit 2
fi
exit 0
"""


SCRIPT_INSTALL = (
    "#!"
    + sys.executable
    + """
import os
import shutil
import sys
from pathlib import Path

args = sys.argv[1:]
if "-d" in args:
    os.execv("/usr/bin/install", ["install", *args])
with Path(os.environ["SCRIPT_COMMAND_LOG"]).open("a", encoding="utf-8") as log:
    log.write("install " + " ".join(args) + "\\n")
shutil.copyfile(args[-2], args[-1])
os.chmod(args[-1], 0o755)
"""
)


SCRIPT_SYSTEMCTL = """#!/bin/sh
echo "systemctl $*" >> "$SCRIPT_COMMAND_LOG"
if [ "$2" = cat ]; then
  echo "# /usr/lib/systemd/user/slipfork.service"
  echo "ExecStart=${SCRIPT_EXEC_START:-/usr/local/bin/slipfork __daemon}"
  exit 0
fi
if [ "$1" = "show" ]; then
  for _arg in "$@"; do
    _unit="$_arg"
  done
  if [ -n "${SCRIPT_UNIT_STATE_DIR:-}" ] && [ -f "${SCRIPT_UNIT_STATE_DIR}/${_unit}.state" ]; then
    cat "${SCRIPT_UNIT_STATE_DIR}/${_unit}.state"
  else
    echo "not-found"
  fi
  exit 0
fi
case "$*" in
  *enable*|*disable*|*daemon-reload*) exit 0 ;;
esac
echo "${SCRIPT_SYSTEMCTL_STATE:-active}"
if [ -n "${SCRIPT_SYSTEMCTL_STDERR:-}" ]; then
  printf '%s\\n' "$SCRIPT_SYSTEMCTL_STDERR" >&2
fi
case "${SCRIPT_SYSTEMCTL_STATE:-active}" in
  active) exit 0 ;;
  *) exit 3 ;;
esac
"""


SCRIPT_LOGINCTL = """#!/bin/sh
echo "loginctl $*" >> "$SCRIPT_COMMAND_LOG"
"""


SCRIPT_AA_STATUS = """#!/bin/sh
echo "aa-status" >> "$SCRIPT_COMMAND_LOG"
if [ -n "${SCRIPT_AA_STATUS_FAIL:-}" ]; then
  echo "apparmor is not loaded" >&2
  exit 1
fi
printf 'profiles are in enforce mode.\\n   slipfork\\n'
"""


# The userns probe `runuser -u <user> -- unshare --user ... -- true` is a live-host property. Ubuntu
# 24.04 runners deny unprivileged user namespaces (AppArmor), so the unit lab cannot run it. The
# droplet runs the same rendered probe for real: `tools/do_vm.py test` installs and checks it.
SCRIPT_UNSHARE = """#!/bin/sh
echo "unshare $*" >> "$SCRIPT_COMMAND_LOG"
exit 0
"""


SCRIPT_ID = """#!/bin/sh
echo "id $*" >> "$SCRIPT_COMMAND_LOG"
echo 1000
"""


def script_bin(tmp_path: Path) -> Path:
    """The one script privileged-verb `PATH` prefix every rendered snippet runs against."""
    bin_dir = tmp_path / "scriptbin"
    bin_dir.mkdir(exist_ok=True)
    for name, body in {
        "install": SCRIPT_INSTALL,
        "slipfork": SCRIPT_SLIPFORK,
        "systemctl": SCRIPT_SYSTEMCTL,
        "aa-status": SCRIPT_AA_STATUS,
        "id": SCRIPT_ID,
        "loginctl": SCRIPT_LOGINCTL,
        "runuser": SCRIPT_RUNUSER,
        "unshare": SCRIPT_UNSHARE,
    }.items():
        _write_executable(bin_dir / name, body)
    return bin_dir
