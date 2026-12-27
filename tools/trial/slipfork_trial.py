#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""The trial's `binary` for the sandbox plugin (trial #361, owner answer #383).

The plugin runs this file with a project checkout as its cwd. Only the subcommands the sandbox
tools use pass: status, up, restart, logs and exec, plus the plugin's own `fork <name> --json` and
`drop <name>` (with -f) that make and drop a fork's checkout. One call is one lab VM hold, or none when a
batch (tools/trial/vm_batch.py) already holds the gate:

1. the checkout is mirrored to /var/lib/slipfork/trial-361-<run>/<project> on the VM (symlinks and
   forbidden names stay here; the VM makes its own repository, so the host's .git never goes over);
2. the allowed `slipfork` subcommand runs there as the `slipfork` user;
3. the VM project tree comes back through a host-side filter: regular files and directories only,
   no forbidden names, nothing written through a link or outside the checkout.

A fork is the host's stand-in for the CLI's snapshot: `<project>/.forks/<name>` is a copy of the host
project without .forks, on a branch named <name>, and `/.forks/` is in the project's .git/info/exclude.
A call from inside that folder runs in the VM's `.forks/<name>` folder. The VM's .forks never goes
up or comes back: a parent call neither deletes nor copies it.

A refusal prints an `{"error": ...}` document with a `next:` line and exits 2 before any VM contact.
"""

from __future__ import annotations

import fcntl
import io
import json
import os
import posixpath
import re
import shlex
import shutil
import stat
import subprocess
import sys
import tarfile
import time
import traceback

import world_forward
from dataclasses import dataclass
from pathlib import Path

TRIAL_ROOT = Path("/var/tmp/slipfork-sandbox-trial")
TRIAL_ROOT_REAL = Path(os.path.realpath(TRIAL_ROOT))
VM_ROOT = "/var/lib/slipfork"
VM_SLIPFORK = "/usr/local/bin/slipfork"
REPO = Path(__file__).resolve().parents[2]
DO_VM = REPO / "tools" / "do_vm.py"
GATE_LOCK = Path("/var/tmp/slipfork-vm-gate.lock")
BATCH_FILE = TRIAL_ROOT / "gate-batch.json"
LOG_FILE = TRIAL_ROOT / "wrapper.log"
SUBCOMMANDS = ("status", "up", "restart", "logs", "exec")
LIFECYCLE = ("fork", "drop")
FORKS = ".forks"
SERVICE = re.compile(r"^[a-z0-9][a-z0-9_-]{0,62}$")
RUN = re.compile(r"^[a-z0-9][a-z0-9-]{0,40}$")
IMAGE_LINE = re.compile(r"^image\s+([A-Za-z0-9][\w-]*)(?:\s+(\S+))?\s*\{\s*$")
SERVICE_LINE = re.compile(r"^\s*service\s+([a-z0-9][a-z0-9_-]*)\s*\{\s*$")
CONTEXT = re.compile(r"^(\.|[A-Za-z0-9_][A-Za-z0-9._/-]*)$")
REPLY_HEADER = re.compile(rb"(?m)^@@SFT rc=(\d+) out=(\d+) err=(\d+)\n")
REFUSED_LINE = re.compile(rb"(?m)^@@SFT refused ([a-z-]+)$")
# Installed dependencies and build caches that live on the VM between the calls of one run: never uploaded, never
# deleted by an upload, never sent back. A world installs its dependencies into its own envs; a dev world's shell may
# write them into the checkout, and those are the caches this list keeps.
CACHES = ("node_modules", ".venv", ".svelte-kit", "__pycache__", ".pytest_cache")
SPARED_TAR = " ".join(f"--exclude={name}" for name in CACHES)
FORBIDDEN = frozenset(
    {
        ".git",
        ".opencode",
        "opencode.json",
        "opencode.jsonc",
        "AGENTS.md",
        "CLAUDE.md",
        ".claude",
        ".agents",
        ".venv",
        "node_modules",
        ".slipfork",
        FORKS,
        ".gitattributes",
    }
)
MAX_COPY_BACK = 64 * 1024 * 1024
CALL_TIMEOUT_SECONDS = 900
TOOL_FOR = {
    "status": "slipfork_status with {}",
    "up": "slipfork_up with {}",
    "restart": 'slipfork_restart with {} or {"service": "<service id>"}',
    "logs": 'slipfork_logs with {"service": "<service id>"}',
    "exec": 'slipfork_exec with {"command": "<shell command>"}',
    "fork": "slipfork_status with {}; the plugin makes forks with opencode run --worktree=<name>",
    "drop": "slipfork_status with {}; the plugin drops a fork when its session ends",
}


def forbidden_name(name: str) -> bool:
    return name in FORBIDDEN or name.startswith("opencode.json")


class Refused(Exception):
    """A request the trial does not allow; raised before any VM contact."""

    def __init__(self, message: str, next_step: str) -> None:
        super().__init__(message)
        self.message = message
        self.next_step = next_step


class CallFailed(Exception):
    """The VM call did not answer with the wrapper's reply framing."""


@dataclass(frozen=True)
class Project:
    """A checkout the agent works in: a project folder, or its fork at <project>/.forks/<name>."""

    host: Path
    run: str
    rest: tuple[str, ...]

    @property
    def vm_run(self) -> str:
        return f"{VM_ROOT}/trial-361-{self.run}"

    @property
    def vm_dir(self) -> str:
        return "/".join((self.vm_run, *self.rest))

    @property
    def fork(self) -> str | None:
        """The fork's name when this checkout is <project>/.forks/<name>, else None."""
        return self.rest[2] if len(self.rest) >= 3 and self.rest[1] == FORKS else None

    @property
    def root_host(self) -> Path:
        """The project folder this checkout belongs to: the checkout itself unless it is a fork."""
        return TRIAL_ROOT_REAL / self.run / self.rest[0]

    @property
    def root_vm_dir(self) -> str:
        return "/".join((self.vm_run, self.rest[0]))


def resolve_project(cwd: str) -> Project:
    """The checkout must be a real folder below TRIAL_ROOT/<run>/, with no link or forbidden name.

    Inside a project, `.forks/<name>` is the one folder named .forks that is allowed: it is a fork."""
    if not os.path.isabs(cwd):
        raise Refused(
            "the trial runs only from an absolute checkout path",
            "start the session in the project folder under /var/tmp/slipfork-sandbox-trial",
        )
    real = os.path.realpath(cwd)
    if os.path.normpath(cwd) != real:
        raise Refused(
            f"{cwd} goes through a symlink",
            "start the session in the real project folder, not a link to it",
        )
    root = os.path.realpath(TRIAL_ROOT)
    rel = os.path.relpath(real, root)
    parts = tuple(rel.split(os.sep))
    if rel == "." or rel.startswith(".."):
        raise Refused(
            f"{real} is outside the trial folder {root}",
            "start the session in a project folder under the trial folder",
        )
    if len(parts) < 2 or not RUN.match(parts[0]):
        raise Refused(
            f"{real} is not a project folder inside a trial run",
            "use /var/tmp/slipfork-sandbox-trial/<run>/<project> as the project folder",
        )
    rest = parts[1:]
    fork_here = len(rest) >= 3 and rest[1] == FORKS
    if fork_here and not SERVICE.match(rest[2]):
        raise Refused(
            f"{real} names a fork that is not a fork name",
            "start the session in a fork the plugin made, or in the project folder",
        )
    for index, part in enumerate(rest):
        if part in ("", ".", ".."):
            raise Refused(
                f"{real} names a folder that is not allowed",
                "use a project folder without .git or .opencode",
            )
        if forbidden_name(part) and not (fork_here and index == 1):
            raise Refused(
                f"{real} names a forbidden folder",
                "use a project folder without .git or .opencode",
            )
    if not os.path.isdir(real):
        raise Refused(
            f"{real} is not a folder", "start the session in an existing project folder"
        )
    return Project(Path(real), parts[0], rest)


def service_context(project: Project, service: str) -> str:
    """The folder of the image that holds `service`. `slipfork exec <service>` must start there: the
    CLI maps the cwd into the container, so a cwd outside the image's build context has no path in it.
    An image without a folder has the context ./<id>, as in the Forkfile reference."""
    try:
        lines = (project.host / "Forkfile").read_text(encoding="utf-8").splitlines()
    except OSError:
        raise Refused(
            "the project has no Forkfile", "call slipfork_status with {}"
        ) from None
    image_dir: str | None = None
    current: str | None = None
    for line in lines:
        image = IMAGE_LINE.match(line)
        if image is not None:
            current = image.group(2) or image.group(1)
            continue
        found = SERVICE_LINE.match(line)
        if found is not None and found.group(1) == service and current is not None:
            image_dir = current
            break
    if image_dir is None:
        raise Refused(
            f"service {service} is not in the Forkfile",
            "call slipfork_exec with a service id from the Forkfile, such as web",
        )
    parts = image_dir.split("/")
    if (
        not CONTEXT.match(image_dir)
        or ".." in parts
        or any(forbidden_name(p) for p in parts if p != ".")
    ):
        raise Refused(
            f"the image folder {image_dir} is not allowed",
            "use an image folder inside the project",
        )
    return image_dir


def check_args(args: list[str]) -> list[str]:
    """The `slipfork` argv the VM runs; anything not on the list is refused with the tool to call."""
    if not args or args[0] not in SUBCOMMANDS + LIFECYCLE:
        name = args[0] if args else "(no subcommand)"
        raise Refused(
            f"slipfork {name} is not on the trial's list: status, up, restart, logs, exec, fork, drop",
            "call one of the slipfork_status, slipfork_up, slipfork_restart, slipfork_logs or slipfork_exec tools",
        )
    cmd, rest = args[0], args[1:]

    def bad(reason: str) -> Refused:
        return Refused(
            f"slipfork {' '.join(args)} is refused by the trial: {reason}",
            f"call {TOOL_FOR[cmd]}",
        )

    if cmd == "status":
        if rest in ([], ["--json"]):
            return ["status", "--json"]
        raise bad("status takes no flags")
    if cmd == "up":
        if not rest:
            return ["up"]
        raise bad("up takes no flags")
    if cmd == "restart":
        if not rest:
            return ["restart"]
        if len(rest) == 2 and rest[0] == "--service" and SERVICE.match(rest[1]):
            return ["restart", "--service", rest[1]]
        raise bad("restart takes at most --service <id>")
    if cmd == "logs":
        if len(rest) == 1 and SERVICE.match(rest[0]):
            return ["logs", rest[0]]
        raise bad("logs takes one service id")
    if cmd == "fork":
        if len(rest) == 2 and rest[1] == "--json" and SERVICE.match(rest[0]):
            return ["fork", rest[0], "--json"]
        raise bad("fork takes a fork name and --json")
    if cmd == "drop":
        flags = rest[1:]
        forced = [flag for flag in flags if flag in ("-f", "--force")]
        if (
            rest
            and SERVICE.match(rest[0])
            and set(flags) <= {"--json", "-f", "--force"}
            and len(forced) <= 1
            and len(flags) == len(set(flags))
        ):
            return [
                "drop",
                rest[0],
                *(["--force"] if forced else []),
                *(["--json"] if "--json" in flags else []),
            ]
        raise bad("drop takes a fork name, then -f and --json at most")
    service = None
    if rest and rest[0] != "--":
        if len(rest) < 2 or not SERVICE.match(rest[0]):
            raise bad("exec takes an optional service id, then -- and the command")
        service, rest = rest[0], rest[1:]
    if len(rest) < 2 or rest[0] != "--":
        raise bad("exec needs -- and a command after it")
    return ["exec", *([service] if service else []), "--", *rest[1:]]


def mirror_up(project: Path) -> tuple[bytes, list[str]]:
    """A tar of the checkout's regular files and folders; links, devices and forbidden names stay here."""
    notes: list[str] = []
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode="w") as tar:
        for dirpath, dirnames, filenames in os.walk(project, followlinks=False):
            here = Path(dirpath)
            kept: list[str] = []
            for name in sorted(dirnames):
                full = here / name
                rel = full.relative_to(project).as_posix()
                if name == ".git":
                    continue
                if forbidden_name(name):
                    notes.append(f"not copied to the VM: {rel} (forbidden name)")
                    continue
                if full.is_symlink():
                    notes.append(f"not copied to the VM: {rel} (symlink)")
                    continue
                kept.append(name)
                tar.add(full, arcname=rel, recursive=False)
            dirnames[:] = kept
            for name in sorted(filenames):
                full = here / name
                rel = full.relative_to(project).as_posix()
                if forbidden_name(name):
                    notes.append(f"not copied to the VM: {rel} (forbidden name)")
                    continue
                if full.is_symlink():
                    notes.append(f"not copied to the VM: {rel} (symlink)")
                    continue
                if not stat.S_ISREG(full.lstat().st_mode):
                    notes.append(f"not copied to the VM: {rel} (not a regular file)")
                    continue
                tar.add(full, arcname=rel, recursive=False)
    return buffer.getvalue(), notes


def uploaded_files(blob: bytes) -> dict[str, bytes]:
    """The regular files of an upload, as the VM was given them: copy-back compares against this."""
    files: dict[str, bytes] = {}
    with tarfile.open(fileobj=io.BytesIO(blob), mode="r:") as tar:
        for member in tar:
            if member.isreg():
                files[posixpath.normpath(member.name)] = tar.extractfile(member).read()
    return files


def _inside_without_links(project: Path, segments: list[str]) -> bool:
    """Creates each folder on the way; false when one of them is a link or a file."""
    current = project
    for segment in segments:
        current = current / segment
        if current.is_symlink() or (current.exists() and not current.is_dir()):
            return False
        current.mkdir(exist_ok=True)
    return True


def copy_back(
    blob: bytes, project: Path, sent: dict[str, bytes] | None = None
) -> tuple[list[str], list[str]]:
    """Writes the VM's changes into the checkout; returns (written, refused).

    `sent` is what the VM was given at upload. A file the VM did not change keeps the host's copy, so an
    edit the agent made while the call ran survives it; a file both sides changed is refused, not overwritten.
    Without `sent` the host's current files count as what the VM was given."""
    written: list[str] = []
    refused: list[str] = []
    total = 0
    with tarfile.open(fileobj=io.BytesIO(blob), mode="r:") as tar:
        for member in tar:
            raw = member.name
            if raw.startswith("/") or ".." in raw.split("/"):
                refused.append(f"{raw}: path leaves the checkout")
                continue
            name = posixpath.normpath(raw)
            if name in (".", ""):
                continue
            segments = name.split("/")
            if segments[0] in (".git", ".slipfork", FORKS):
                # The VM's own repository, the project's state and the VM's forks never come back; not a refusal.
                continue
            if any(forbidden_name(segment) for segment in segments):
                refused.append(f"{raw}: forbidden name")
                continue
            if not (member.isreg() or member.isdir()):
                refused.append(f"{raw}: not a regular file or folder")
                continue
            if member.isdir():
                if not _inside_without_links(project, segments):
                    refused.append(f"{raw}: a link or a file is in the way")
                continue
            if not _inside_without_links(project, segments[:-1]):
                refused.append(f"{raw}: a link or a file is in the way")
                continue
            dest = project.joinpath(*segments)
            if dest.is_symlink() or dest.is_dir():
                refused.append(f"{raw}: the checkout has a link or folder there")
                continue
            total += member.size
            if total > MAX_COPY_BACK:
                refused.append("copy-back size limit reached; the rest is not copied")
                break
            data = tar.extractfile(member).read()
            if dest.is_file() and dest.read_bytes() == data:
                # Only changed files are written: a rewrite would move the mtime that a service reads as an edit.
                continue
            if sent is not None:
                was = sent.get(name)
                if was is not None and data == was:
                    # The VM did not change this file: the host's copy (maybe edited during the call) stays.
                    continue
                if dest.is_file() and dest.read_bytes() != was:
                    # The host and the VM both changed it during the call: the host copy is kept, and the note says so.
                    refused.append(
                        f"{raw}: changed on the host and in the VM during the call; the host copy is kept"
                    )
                    continue
            fd = os.open(
                dest, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_NOFOLLOW, 0o644
            )
            with os.fdopen(fd, "wb") as handle:
                handle.write(data)
            # The VM's mtime is kept: the host file then says when it last changed, not when it came back.
            os.utime(dest, (member.mtime, member.mtime))
            written.append(name)
    return written, refused


def host_name(value: object, vm_dir: str, host_dir: str) -> object:
    """A VM path of this project, named as the host folder: the plugin matches a world to a session by it."""
    if not isinstance(value, str):
        return value
    norm = posixpath.normpath(value)
    if norm == vm_dir:
        return host_dir
    if norm.startswith(vm_dir + "/"):
        return host_dir + norm[len(vm_dir) :]
    return value


def host_row(row: dict[str, object], vm_dir: str, host_dir: str) -> dict[str, object]:
    out = {
        key: host_name(value, vm_dir, host_dir) if key in ("path", "project") else value
        for key, value in row.items()
    }
    forks = row.get("forks")
    if isinstance(forks, list):
        out["forks"] = [
            host_row(child, vm_dir, host_dir) if isinstance(child, dict) else child
            for child in forks
        ]
    return out


def inside_vm(path: str, vm_dir: str) -> bool:
    norm = posixpath.normpath(path)
    return norm == vm_dir or norm.startswith(vm_dir + "/")


def filter_status(out: bytes, vm_dir: str, host_dir: str) -> bytes:
    """Only this project's worlds leave the trial (the project and its forks), with paths named as the host's;
    other people's worlds on the VM stay there."""
    try:
        doc = json.loads(out.decode("utf-8"))
    except (UnicodeDecodeError, ValueError):
        return out
    worlds = doc.get("worlds") if isinstance(doc, dict) else None
    if not isinstance(worlds, list):
        return out
    mine = [
        host_row(row, vm_dir, host_dir)
        for row in worlds
        if isinstance(row, dict) and inside_vm(str(row.get("path", "")), vm_dir)
    ]
    return json.dumps({"worlds": mine}).encode("utf-8")


def map_paths(blob: bytes, vm_dir: str, host_dir: str) -> bytes:
    """Every VM path under `vm_dir` in a reply, named as the host folder: JSON paths and error text alike."""
    pattern = re.escape(vm_dir.encode("utf-8")) + rb"(?![A-Za-z0-9._-])"
    host = host_dir.encode("utf-8")
    return re.sub(pattern, lambda _match: host, blob)


def remote_script(project: Project, args: list[str], subdir: str) -> str:
    """The bash the VM runs as root; it hands the slipfork call to the `slipfork` user, in `subdir`.

    The upload is incremental: it writes only the files whose content differs from the VM's copy, and deletes only
    the files the previous upload wrote and this one does not carry. Every other file keeps its content and its
    mtime: a running world's file watchers read a rewritten or removed file as a change.
    """
    quote = shlex.quote
    # the directories the upload never writes into, at any depth: a dependency tree's links (pnpm's node_modules, a
    # venv's bin/python) are the world's own and are never entered or removed
    prune = " -o ".join(f"-name {quote(name)}" for name in sorted(FORBIDDEN))
    command = " ".join(quote(arg) for arg in args)
    cwd_vm = project.vm_dir if subdir == "." else f"{project.vm_dir}/{subdir}"
    lines = [
        "set -u",
        "export LC_ALL=C",
        "PROJ=" + quote(project.vm_dir),
        "TRIAL=" + quote(project.vm_run),
        'case "$(realpath -m "$PROJ")" in "$TRIAL"/*) ;; *) echo "@@SFT refused vm-path"; exit 0 ;; esac',
        'mkdir -p "$PROJ" "$TRIAL/.io" || { echo "@@SFT refused mkdir"; exit 0; }',
        'STAGE="$TRIAL/.io/stage"; MANI="$TRIAL/.io/manifest"; NEW="$TRIAL/.io/manifest.new"',
        'rm -rf "$STAGE" "$NEW"; mkdir -p "$STAGE"; tar -x --no-same-owner -C "$STAGE"',
        '(cd "$STAGE" && find . -type f -printf "%P\\n" | sort) > "$NEW"',
        'touch "$MANI"',
        # links a world can plant under the project are removed before any compare or copy: cmp, cp and mkdir as root
        # would follow them. The VM's forks, project state and repository are left alone.
        'find "$PROJ" \\( -type d \\( '
        + prune
        + " \\) -prune \\) -o -type l -exec rm -f {} +",
        # written: only the files that differ from the VM's copy
        # the VM's own state is never written or deleted by an upload: its forks, its project state and its repository
        'while IFS= read -r f; do case "$f" in .forks/*|.slipfork/*|.git/*) continue;; esac; if ! cmp -s "$STAGE/$f" "$PROJ/$f"; then mkdir -p "$(dirname "$PROJ/$f")" && cp -f "$STAGE/$f" "$PROJ/$f"; fi; done < "$NEW"',
        # deleted: only what the previous upload wrote and this one does not carry
        'sort "$MANI" | comm -23 - "$NEW" | while IFS= read -r f; do case "$f" in .forks/*|.slipfork/*|.git/*) continue;; esac; rm -f "$PROJ/$f"; done',
        'mv -f "$NEW" "$MANI"; rm -rf "$STAGE"',
        # Git runs as the slipfork user, who owns the project the world writes, with hooks and the
        # fsmonitor off: a repository the world can write must never run its code as root.
        'GIT="/usr/sbin/runuser -u slipfork -- env -i HOME=/home/slipfork PATH=/usr/bin:/bin git -c core.hooksPath=/dev/null -c core.fsmonitor=false -c user.name=trial -c user.email=trial@slipfork.invalid -c commit.gpgsign=false"',
        'chown -R slipfork:slipfork "$PROJ"',
        'if [ ! -d "$PROJ/.git" ]; then $GIT -C "$PROJ" init -q -b main; fi',
        '$GIT -C "$PROJ" add -A',
        '$GIT -C "$PROJ" diff --cached --quiet || $GIT -C "$PROJ" commit -qm "trial: copy from host"',
        'chown -R slipfork:slipfork "$TRIAL"',
        'IO="$TRIAL/.io/call-$$"; mkdir -p "$IO" && chown slipfork:slipfork "$IO"',
        "cd "
        + quote(cwd_vm)
        + " && /usr/sbin/runuser -u slipfork -- env -i HOME=/home/slipfork "
        "PATH=/usr/local/bin:/usr/bin:/bin XDG_RUNTIME_DIR=/run/user/$(id -u slipfork) "
        + VM_SLIPFORK
        + " "
        + command
        + ' > "$IO/out" 2> "$IO/err"; RC=$?',
        'printf "@@SFT rc=%s out=%s err=%s\\n" "$RC" "$(stat -c %s "$IO/out")" "$(stat -c %s "$IO/err")"',
        'cat "$IO/out" "$IO/err"',
        # The VM's forks stay on the VM: they are never sent back.
        f'tar -c --exclude="./.forks" --exclude="./.forks/*" {SPARED_TAR} -C "$PROJ" .',
        'rm -rf "$IO"',
    ]
    return "\n".join(lines)


def git_out(cwd: Path, *args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["git", "-C", str(cwd), *args],
        capture_output=True,
        text=True,
        check=False,
    )


def host_fork_dir(root: Path, name: str) -> Path:
    return root / FORKS / name


def create_host_fork(root: Path, name: str) -> Path:
    """The host's stand-in for the CLI's snapshot: a copy of the project without .forks, on branch <name>.

    `/.forks/` goes into the project's .git/info/exclude first, so the parent never shows the forks as
    untracked, and the copy carries the same exclude."""
    target = host_fork_dir(root, name)
    exclude = root / ".git" / "info" / "exclude"
    exclude.parent.mkdir(parents=True, exist_ok=True)
    text = exclude.read_text(encoding="utf-8") if exclude.exists() else ""
    if "/.forks/" not in text.splitlines():
        separator = "" if not text or text.endswith("\n") else "\n"
        exclude.write_text(text + separator + "/.forks/\n", encoding="utf-8")
    (root / FORKS).mkdir(exist_ok=True)
    shutil.copytree(root, target, symlinks=True, ignore=shutil.ignore_patterns(FORKS))
    done = git_out(target, "checkout", "-q", "-b", name)
    if done.returncode != 0:
        shutil.rmtree(target)
        raise RuntimeError(
            f"git could not branch fork {name}: {done.stderr.strip()[-200:]}"
        )
    return target


def fork_holds_work(target: Path, name: str) -> str | None:
    """The CLI's drop refusal, read from the host copy: uncommitted changes, or commits that no other
    branch or remote of the fork's repository has. None when the fork may go."""
    status = git_out(target, "status", "--porcelain", "--untracked-files=all")
    if status.returncode != 0:
        return "cannot be checked: git cannot read its status"
    if status.stdout.strip():
        return "has uncommitted changes"
    # `--all` names HEAD too, and HEAD points at the fork's own branch: both are left out of the other refs.
    only = git_out(
        target,
        "rev-list",
        name,
        "--not",
        "--exclude=HEAD",
        f"--exclude=refs/heads/{name}",
        "--all",
    )
    if only.returncode != 0:
        return "cannot be checked: git cannot list its commits"
    if only.stdout.strip():
        return "holds commits that no other branch or remote has"
    return None


def run_lock(locks: Path, run: str) -> int:
    """One Slipfork call at a time per run, as on a host where one tool finishes before the next starts.
    Two calls in flight would each sync the VM folder under the other's work. The lock is held until the
    process exits, which is when the call is over."""
    locks.mkdir(parents=True, exist_ok=True)
    fd = os.open(locks / f"{run}.lock", os.O_RDWR | os.O_CREAT, 0o600)
    fcntl.flock(fd, fcntl.LOCK_EX)
    return fd


def batch_live() -> bool:
    """True when a batch holds the gate for us: its pid is alive and the lock is taken."""
    try:
        batch = json.loads(BATCH_FILE.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return False
    pid = batch.get("pid") if isinstance(batch, dict) else None
    if not isinstance(pid, int):
        return False
    try:
        os.kill(pid, 0)
    except OSError:
        return False
    try:
        fd = os.open(GATE_LOCK, os.O_RDONLY)
    except OSError:
        return False
    try:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return True
        fcntl.flock(fd, fcntl.LOCK_UN)
        return False
    finally:
        os.close(fd)


def vm_call(script: str, upload: bytes, held: bool) -> bytes:
    env = dict(os.environ)
    if held:
        env["SLIPFORK_VM_GATE_HELD"] = "1"
    else:
        env.pop("SLIPFORK_VM_GATE_HELD", None)
    result = subprocess.run(
        [str(DO_VM), "ssh", "--", "bash", "-c", script],
        input=upload,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        env=env,
        # do_vm keeps its known-hosts state under the repository it runs in: never the project's.
        cwd=REPO,
        timeout=CALL_TIMEOUT_SECONDS,
        check=False,
    )
    if result.stderr:
        sys.stderr.write(result.stderr.decode("utf-8", "replace"))
    return result.stdout


def split_reply(blob: bytes) -> tuple[int, bytes, bytes, bytes]:
    refused = REFUSED_LINE.search(blob)
    if refused is not None:
        raise Refused(
            f"the VM refused the call ({refused.group(1).decode()})",
            "check the trial's project folder and call the tool again",
        )
    header = REPLY_HEADER.search(blob)
    if header is None:
        raise CallFailed("the VM did not answer with the trial's reply framing")
    rc, n_out, n_err = (int(value) for value in header.groups())
    start = header.end()
    out = blob[start : start + n_out]
    err = blob[start + n_out : start + n_out + n_err]
    return rc, out, err, blob[start + n_out + n_err :]


def lifecycle(
    project: Project, args: list[str], upload: bytes, held: bool
) -> tuple[int, bytes, bytes, bytes]:
    """`fork` and `drop`: the VM makes or drops the fork's checkout; the host copy follows in finish_lifecycle.

    A drop checks the host copy first, as the CLI would: a refusal makes no VM call. The VM is then told
    to force, because its copy of the fork lacks the host's commits and the host check has already decided."""
    if project.fork is not None or len(project.rest) != 1:
        raise Refused(
            "fork and drop run from the project folder, not from a fork or a subfolder",
            "start the session in the project folder the fork belongs to",
        )
    name = args[1]
    target = host_fork_dir(project.host, name)
    if args[0] == "fork":
        if os.path.lexists(target):
            raise Refused(
                f"a fork folder named {name} is already on the host",
                "start the session with a new worktree name",
            )
        vm_args = ["fork", name, "--json"]
    else:
        if os.path.lexists(target) and "--force" not in args:
            reason = fork_holds_work(target, name)
            if reason is not None:
                raise Refused(
                    f"fork {name} {reason}",
                    "commit and push the fork's work, then drop it again; a fork with work is dropped by hand with -f",
                )
        vm_args = ["drop", name, "--force", "--json"]
    rc, out, err, back = split_reply(
        vm_call(remote_script(project, vm_args, "."), upload, held)
    )
    return rc, out, err, back


def finish_lifecycle(project: Project, args: list[str]) -> None:
    """After the VM made the fork: the host copy. After the VM dropped it: the host copy goes."""
    name = args[1]
    if args[0] == "fork":
        try:
            create_host_fork(project.root_host, name)
        except (OSError, RuntimeError) as error:
            raise CallFailed(
                f"the VM made fork {name}, but the host copy failed: {error}"
            ) from None
        return
    target = host_fork_dir(project.root_host, name)
    if os.path.lexists(target):
        shutil.rmtree(target)


def log_call(entry: dict[str, object]) -> None:
    TRIAL_ROOT.mkdir(parents=True, exist_ok=True)
    with LOG_FILE.open("a", encoding="utf-8") as handle:
        handle.write(json.dumps(entry, sort_keys=True) + "\n")


def fail(error: Refused | CallFailed, code: str) -> int:
    message = error.message if isinstance(error, Refused) else str(error)
    next_step = (
        error.next_step
        if isinstance(error, Refused)
        else "run slipfork_status with {} to see the world"
    )
    print(json.dumps({"error": {"code": code, "message": message, "next": next_step}}))
    return 2 if isinstance(error, Refused) else 1


def main(argv: list[str]) -> int:
    """The wrapper's entry: an unexpected error is logged with its traceback and answered as a JSON error,
    because the plugin reads a failure only from that document and a bare traceback reads as nothing."""
    try:
        return serve(argv)
    except Exception as error:  # noqa: BLE001 - every failure leaves as one JSON document
        TRIAL_ROOT.mkdir(parents=True, exist_ok=True)
        with (TRIAL_ROOT / "wrapper-errors.log").open("a", encoding="utf-8") as handle:
            handle.write(
                f"{int(time.time())} argv={argv!r} cwd={os.getcwd()}\n"
                + traceback.format_exc()
            )
        print(
            json.dumps(
                {
                    "error": {
                        "code": "trial-failed",
                        "message": f"{type(error).__name__}: {str(error)[:200]}",
                        "next": "run slipfork_status with {} to see the world; the trial logs the traceback in wrapper-errors.log",
                    }
                }
            )
        )
        return 1


def serve(argv: list[str]) -> int:
    started = time.monotonic()
    try:
        project = resolve_project(os.getcwd())
        args = check_args(argv)
    except Refused as error:
        return fail(error, "trial-refused")
    held = batch_live()
    run_lock(TRIAL_ROOT / ".locks", project.run)
    try:
        subdir = (
            service_context(project, args[1])
            if args[0] == "exec" and args[1] != "--"
            else "."
        )
    except Refused as error:
        return fail(error, "trial-refused")
    upload, notes = mirror_up(project.host)
    try:
        if args[0] in LIFECYCLE:
            rc, out, err, back = lifecycle(project, args, upload, held)
        else:
            rc, out, err, back = split_reply(
                vm_call(remote_script(project, args, subdir), upload, held)
            )
    except Refused as error:
        return fail(error, "trial-refused")
    except CallFailed as error:
        return fail(error, "vm-call-failed")
    written, back_refused = copy_back(back, project.host, uploaded_files(upload))
    try:
        if rc == 0 and args[0] in LIFECYCLE:
            finish_lifecycle(project, args)
    except CallFailed as error:
        return fail(error, "vm-call-failed")
    if rc == 0 and args[0] == "status":
        out = filter_status(out, project.root_vm_dir, str(project.root_host))
    if args[0] in LIFECYCLE:
        # The VM's paths are named as the host's: the plugin matches the fork's checkout by its folder.
        out = map_paths(out, project.root_vm_dir, str(project.root_host))
        err = map_paths(err, project.root_vm_dir, str(project.root_host))
    # A world's URL leaves with the host's forward port, so the agent's browser and curl reach the world.
    port = world_forward.published_port()
    if port is not None:
        out = world_forward.forward_urls(out, port)
        err = world_forward.forward_urls(err, port)
    sys.stdout.buffer.write(out)
    sys.stderr.buffer.write(err)
    # The notes stay out of the agent's output, as a real host shows none of them: the log keeps them.
    shown = notes + back_refused
    log_call(
        {
            "t": int(time.time()),
            "run": project.run,
            "project": "/".join(project.rest),
            "cmd": args[0],
            "fork": args[1] if args[0] in LIFECYCLE else None,
            "vm_cwd_folder": subdir,
            "rc": rc,
            "held_by_batch": held,
            "seconds": round(time.monotonic() - started, 1),
            "up_bytes": len(upload),
            "back_files": len(written),
            "back_names": written[:8],
            "back_refused": len(back_refused),
            "notes": shown[:8],
            "notes_total": len(shown),
        }
    )
    return rc


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
