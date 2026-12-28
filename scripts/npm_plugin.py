#!/usr/bin/env python3
"""The OpenCode plugin's npm release: `@offworldnexus/opencode-slipfork`.

  check                        package.json matches the workspace version and its metadata
  pack --version V --out DIR   stamp a staging copy, `npm pack` it, verify every tracked file is in
  prove TARBALL                install it into an empty folder and check OpenCode loads it
  publish TARBALL --tag TAG    publish it, unless that exact version is already on npm

V is the workspace version (stable, tag `latest`) or a prerelease of it (nightly, tag `nightly`).
`scripts/release_stamp.py stamp --field npm` computes the nightly one. CI packs once, proves that
same tarball and publishes it. Run as `python3 scripts/npm_plugin.py <command>` (stdlib only), not
`uv run`: it prepends its interpreter's script folder (/usr/local/bin on the runner) to PATH, shadowing
the Node and npm setup-node installed.
"""

from __future__ import annotations

import argparse
import base64
import json
import os
import re
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
import urllib.request
from pathlib import Path
from urllib.parse import quote

PACKAGE_NAME = "@offworldnexus/opencode-slipfork"
# The plugin id the package's `src/index.ts` registers; OpenCode lists it under this id.
PLUGIN_ID = "slipfork"
# The OpenCode CLI CI installs (`npm install -g @opencode/cli@2.6.7`); `prove` refuses any other.
OPENCODE_VERSION = "2.6.7"
REPO = Path(__file__).resolve().parent.parent
PACKAGE_REL = "packages/opencode-slipfork"
PACKAGE_DIR = REPO / PACKAGE_REL
# npm's and Node's minimums for trusted publishing (OIDC), per https://docs.npmjs.com/trusted-publishers.
MIN_NPM = (11, 5, 1)
MIN_NODE = (22, 14, 0)
# OpenCode loads a project's plugins when a client first asks about that project.
LOAD_TIMEOUT = 90.0


class Failure(Exception):
    """A failed check. Printed as `error: <what>; next: <remedy>`."""

    def __init__(self, what: str, remedy: str) -> None:
        super().__init__(f"{what}; next: {remedy}")


def workspace_version() -> str:
    cargo = tomllib.loads((REPO / "Cargo.toml").read_text(encoding="utf-8"))
    return cargo["workspace"]["package"]["version"]


def read_json(path: Path) -> dict:
    return json.loads(path.read_text(encoding="utf-8"))


def run(
    argv: list[str],
    *,
    cwd: Path | None = None,
    env: dict[str, str] | None = None,
    timeout: float = 300,
) -> subprocess.CompletedProcess[str]:
    try:
        return subprocess.run(
            argv,
            cwd=cwd,
            env=env,
            capture_output=True,
            text=True,
            timeout=timeout,
            check=False,
        )
    except FileNotFoundError as exc:
        raise Failure(
            f"{argv[0]} is not installed", f"install {argv[0]} and rerun"
        ) from exc
    except subprocess.TimeoutExpired as exc:
        raise Failure(
            f"{argv[0]} ran past {timeout:g}s",
            "rerun it; a run that never ends proves nothing",
        ) from exc


def tail(proc: subprocess.CompletedProcess[str]) -> str:
    lines = [
        line for line in (proc.stderr + "\n" + proc.stdout).splitlines() if line.strip()
    ]
    return " | ".join(lines[-3:])[-400:]


def must_succeed(
    proc: subprocess.CompletedProcess[str], what: str, remedy: str
) -> None:
    if proc.returncode != 0:
        raise Failure(f"{what} exited {proc.returncode}: {tail(proc)}", remedy)


def git_tracked() -> list[str]:
    """Every file git tracks under the package, relative to it (the index, so staged files count)."""
    proc = run(["git", "-C", str(REPO), "ls-files", "-z", "--", PACKAGE_REL])
    must_succeed(proc, "git ls-files", "run this from a git checkout of Slipfork")
    prefix = PACKAGE_REL + "/"
    return [path.removeprefix(prefix) for path in proc.stdout.split("\0") if path]


def must_pack(rel: str) -> bool:
    """Tracked files the tarball never needs: the tests, TypeScript and bun configs, and the gitignore."""
    return not (
        rel.startswith("tests/") or rel in ("tsconfig.json", "bun.lock", ".gitignore")
    )


def check() -> str:
    version = workspace_version()
    manifest = read_json(PACKAGE_DIR / "package.json")
    if manifest.get("name") != PACKAGE_NAME:
        raise Failure(
            f"package.json name is {manifest.get('name')!r}",
            f'set "name" to "{PACKAGE_NAME}"',
        )
    if manifest.get("version") != version:
        raise Failure(
            f"package.json version {manifest.get('version')} is not the workspace version {version}",
            f'set "version" to "{version}" in {PACKAGE_REL}/package.json',
        )
    if manifest.get("publishConfig", {}).get("access") != "public":
        raise Failure(
            "package.json does not publish publicly",
            'add "publishConfig": {"access": "public"}',
        )
    if manifest.get("repository", {}).get("directory") != PACKAGE_REL:
        raise Failure(
            "package.json repository.directory is not the plugin folder",
            f'set "repository.directory" to "{PACKAGE_REL}"',
        )
    print(f"ok   {PACKAGE_NAME}@{version} matches the workspace and publishes publicly")
    return version


def tarball_files(tarball: Path) -> set[str]:
    with tarfile.open(tarball, "r:gz") as archive:
        return {
            m.name.removeprefix("package/") for m in archive.getmembers() if m.isfile()
        }


def tarball_manifest(tarball: Path) -> dict:
    with tarfile.open(tarball, "r:gz") as archive:
        try:
            member = archive.extractfile("package/package.json")
        except KeyError as exc:
            raise Failure(
                f"{tarball.name} has no package/package.json", "pack it with `pack`"
            ) from exc
        if member is None:
            raise Failure(
                f"{tarball.name} has no readable package/package.json",
                "pack it with `pack`",
            )
        return json.loads(member.read().decode("utf-8"))


def verify_contents(tarball: Path, version: str) -> None:
    packed = tarball_files(tarball)
    missing = [rel for rel in git_tracked() if must_pack(rel) and rel not in packed]
    if missing:
        raise Failure(
            f"{tarball.name} is missing {', '.join(missing)}",
            "add it to files in package.json",
        )
    if tarball_manifest(tarball).get("version") != version:
        raise Failure(
            f"{tarball.name} does not carry version {version}",
            "rerun pack with the same --version",
        )


def pack(version: str, out: Path) -> Path:
    base = workspace_version()
    if not re.fullmatch(rf"{re.escape(base)}(?:-[0-9A-Za-z.-]+)?", version):
        raise Failure(
            f"version {version!r} is neither {base} nor a prerelease of it",
            f"pass --version {base}, or a nightly such as {base}-nightly.<YYYYMMDD>.<run>.g<sha7>",
        )
    out.mkdir(parents=True, exist_ok=True)
    out = out.resolve()
    stage = Path(tempfile.mkdtemp(prefix=".npm-stage-", dir=out))
    try:
        # Stage only what git tracks, so an untracked local file can never ride along. The copy is
        # stamped; the checkout is never touched.
        package_stage = stage / "package"
        for rel in git_tracked():
            source = PACKAGE_DIR / rel
            if not source.is_file():
                raise Failure(
                    f"tracked file {PACKAGE_REL}/{rel} is missing from the checkout",
                    "restore it, or git rm it",
                )
            target = package_stage / rel
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(source, target)
        manifest_path = package_stage / "package.json"
        manifest = read_json(manifest_path)
        manifest["version"] = version
        manifest_path.write_text(
            json.dumps(manifest, indent=2) + "\n", encoding="utf-8"
        )
        proc = run(
            ["npm", "pack", "--ignore-scripts", "--pack-destination", str(out)],
            cwd=package_stage,
        )
        must_succeed(
            proc, "npm pack", f"run `npm pack` in {PACKAGE_REL} to see the error"
        )
        # `npm pack` prints the name of the tarball it wrote as its last stdout line in every major.
        lines = proc.stdout.strip().splitlines()
        tarball = out / (lines[-1].strip() if lines else "")
        if not tarball.is_file():
            raise Failure(
                "npm pack named no tarball it wrote",
                f"run `npm pack` in {PACKAGE_REL} by hand",
            )
        try:
            verify_contents(tarball, version)
        except Failure:
            tarball.unlink(missing_ok=True)
            raise
    finally:
        shutil.rmtree(stage, ignore_errors=True)
    print(f"ok   packed {tarball.name} as {version}; every tracked file is in it")
    return tarball


def scratch_root() -> Path:
    """Where `prove` puts its work folder: `$TMPDIR` when it is disk, else `/var/tmp`, never RAM `/tmp`."""
    candidate = os.environ.get("TMPDIR", "")
    if (
        candidate.startswith("/")
        and candidate != "/tmp"
        and not candidate.startswith("/tmp/")
    ):
        return Path(candidate)
    return Path("/var/tmp")


def isolated_env(work: Path) -> dict[str, str]:
    """A throwaway HOME and XDG tree: the proof never reads or signals a user's own OpenCode."""
    folders = {
        "HOME": "home",
        "TMPDIR": "tmp",
        "XDG_CONFIG_HOME": "config",
        "XDG_STATE_HOME": "state",
        "XDG_DATA_HOME": "data",
        "XDG_CACHE_HOME": "cache",
        "XDG_RUNTIME_DIR": "run",
    }
    env = {"PATH": os.environ.get("PATH", "")}
    for key, folder in folders.items():
        env[key] = str(work / folder)
        (work / folder).mkdir(parents=True, exist_ok=True)
    (work / "run").chmod(0o700)
    return env


def opencode_binary(name: str) -> str:
    binary = shutil.which(name)
    if binary is None:
        raise Failure(
            f"{name} is not on PATH",
            f"npm install -g @opencode/cli@{OPENCODE_VERSION}, then rerun",
        )
    proc = run([binary, "--version"], timeout=60)
    must_succeed(
        proc,
        f"{name} --version",
        f"npm install -g @opencode/cli@{OPENCODE_VERSION}, then rerun",
    )
    if OPENCODE_VERSION not in proc.stdout:
        raise Failure(
            f"{name} is {proc.stdout.strip()!r}, not {OPENCODE_VERSION}",
            f"npm install -g @opencode/cli@{OPENCODE_VERSION}, then rerun",
        )
    return binary


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
        probe.bind(("127.0.0.1", 0))
        return int(probe.getsockname()[1])


def plugin_rows(base: str, project: Path, password: str) -> list[dict] | None:
    """OpenCode's own plugin list for `project`, or None while the server is not answering yet."""
    url = f"{base}/api/plugin?location[directory]={quote(str(project), safe='/')}"
    request = urllib.request.Request(url)
    token = base64.b64encode(f"opencode:{password}".encode()).decode()
    request.add_header("Authorization", f"Basic {token}")
    try:
        with urllib.request.urlopen(request, timeout=10) as reply:
            return json.loads(reply.read().decode("utf-8"))["data"]
    except (OSError, ValueError, KeyError):
        return None


def stop_server(server: subprocess.Popen[str]) -> None:
    """End the server's whole process group: it runs in its own session, so nothing else is signalled."""
    group = server.pid
    try:
        os.killpg(group, signal.SIGTERM)
    except ProcessLookupError:
        pass
    try:
        server.wait(timeout=10)
    except subprocess.TimeoutExpired:
        server.kill()
        server.wait()
    try:
        os.killpg(group, signal.SIGKILL)
    except ProcessLookupError:
        pass


def load_verdict(rows: list[dict], installed: Path, log: str) -> str:
    """Judge the installed plugin from OpenCode's own list; the log line is only the error detail."""
    matches = [row for row in rows if row.get("id") == PLUGIN_ID]
    if not matches:
        detail = next(
            (line for line in log.splitlines() if "failed to load plugin" in line),
            log.strip()[-300:],
        )
        raise Failure(
            f"OpenCode does not list the plugin {PLUGIN_ID!r} ({detail[-300:]})",
            "fix the package so src/index.ts and every file it imports are in the tarball",
        )
    row = matches[0]
    state = row.get("state", {})
    source = row.get("source", {})
    if state.get("status") == "failed":
        raise Failure(
            f"OpenCode failed to load {PLUGIN_ID!r}: {state.get('error', '')[-300:]}",
            "fix the package so src/index.ts and every file it imports are in the tarball",
        )
    if state.get("status") != "active":
        raise Failure(
            f"OpenCode lists {PLUGIN_ID!r} in state {state!r}",
            "rerun prove on a fresh tarball",
        )
    if source.get("type") != "local" or source.get("path") not in {
        str(installed),
        str(installed.resolve()),
    }:
        raise Failure(
            f"OpenCode lists {PLUGIN_ID!r} from {source!r}, not the installed copy",
            "rerun prove; the config must name the installed package folder",
        )
    return f"OpenCode lists {PLUGIN_ID!r} as active from {installed}"


def loaded_by_opencode(
    binary: str, project: Path, env: dict[str, str], installed: Path, work: Path
) -> str:
    """Ask a private `opencode serve` for its plugin list, until the installed plugin is listed or the time is up."""
    port = free_port()
    password = secrets.token_hex(16)
    serve_env = {**env, "OPENCODE_PASSWORD": password}
    log = work / "serve.log"
    base = f"http://127.0.0.1:{port}"
    with log.open("w", encoding="utf-8") as sink:
        server = subprocess.Popen(
            [
                binary,
                "serve",
                "--hostname",
                "127.0.0.1",
                "--port",
                str(port),
                "--print-logs",
            ],
            cwd=project,
            env=serve_env,
            stdin=subprocess.DEVNULL,
            stdout=sink,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
    try:
        deadline = time.monotonic() + LOAD_TIMEOUT
        while time.monotonic() < deadline:
            if server.poll() is not None:
                raise Failure(
                    f"opencode serve exited with {server.returncode}",
                    "run `opencode serve --print-logs` in a project by hand",
                )
            rows = plugin_rows(base, project, password)
            if rows is not None and any(row.get("id") == PLUGIN_ID for row in rows):
                break
            time.sleep(1)
        else:
            rows = plugin_rows(base, project, password) or []
        return load_verdict(
            rows, installed, log.read_text(encoding="utf-8", errors="replace")
        )
    finally:
        stop_server(server)


def prove(tarball: Path, opencode: str) -> None:
    tarball = tarball.resolve()
    expected = tarball_manifest(tarball)
    if expected.get("name") != PACKAGE_NAME:
        raise Failure(
            f"{tarball.name} is {expected.get('name')!r}, not {PACKAGE_NAME}",
            "pack the plugin with `pack`",
        )
    binary = opencode_binary(opencode)
    work = Path(tempfile.mkdtemp(prefix="npm-prove-", dir=scratch_root()))
    try:
        env = isolated_env(work)
        install = work / "install"
        install.mkdir()
        proc = run(
            [
                "npm",
                "install",
                "--ignore-scripts",
                "--no-audit",
                "--no-fund",
                str(tarball),
            ],
            cwd=install,
            env=env,
            timeout=900,
        )
        must_succeed(
            proc,
            f"npm install of {tarball.name}",
            "check the network to registry.npmjs.org, then rerun",
        )
        installed = install / "node_modules" / PACKAGE_NAME
        if not (installed / "package.json").is_file():
            raise Failure(
                f"npm installed no {PACKAGE_NAME} folder",
                "list the tarball with `tar -tzf`",
            )
        if read_json(installed / "package.json").get("version") != expected.get(
            "version"
        ):
            raise Failure(
                f"the installed {PACKAGE_NAME} is not {expected.get('version')}",
                "rerun prove on a fresh tarball",
            )
        project = work / "project"
        config = project / "opencode.jsonc"
        config.parent.mkdir(parents=True, exist_ok=True)
        config.write_text(
            json.dumps({"plugins": [str(installed)]}, indent=2) + "\n",
            encoding="utf-8",
        )
        verdict = loaded_by_opencode(binary, project, env, installed, work)
        print(f"ok   {expected['name']}@{expected['version']}: {verdict}")
    finally:
        shutil.rmtree(work, ignore_errors=True)


def semver(text: str) -> tuple[int, ...] | None:
    match = re.match(r"v?(\d+)\.(\d+)\.(\d+)", text.strip())
    return tuple(int(part) for part in match.groups()) if match else None


def check_npm() -> None:
    """npm and the node it runs under (`#!/usr/bin/env node`, so the node on PATH) must accept OIDC."""
    proc = run(["npm", "--version"])
    must_succeed(proc, "npm --version", "install Node.js 24, which bundles npm")
    npm = proc.stdout.strip()
    npm_version = semver(npm)
    if npm_version is None or npm_version < MIN_NPM:
        raise Failure(
            f"npm {npm} predates trusted publishing",
            "npm install -g npm@^11.5.1, then rerun",
        )
    proc = run(["node", "--version"])
    must_succeed(proc, "node --version", "install Node.js 24")
    node = proc.stdout.strip().removeprefix("v")
    node_version = semver(node)
    if node_version is None or node_version < MIN_NODE:
        raise Failure(
            f"node {node} predates trusted publishing",
            "install Node.js 24, which CI uses, then rerun",
        )
    print(f"ok   npm {npm} on node {node} accept trusted publishing")


def package_absent(name: str) -> bool:
    """True when the registry has no package of this name at all (E404), not merely no such version."""
    proc = run(["npm", "view", name, "name", "--json"], timeout=120)
    if proc.returncode == 0:
        return False
    if "E404" in proc.stderr:
        return True
    raise Failure(
        f"the registry did not answer for {name}: {tail(proc)}",
        "rerun this job; nothing was published",
    )


def on_registry(name: str, version: str) -> bool:
    proc = run(["npm", "view", f"{name}@{version}", "version", "--json"], timeout=120)
    if proc.returncode == 0:
        found = json.loads(proc.stdout) if proc.stdout.strip() else None
        return found == version or (isinstance(found, list) and version in found)
    if "E404" in proc.stderr:
        return False
    raise Failure(
        f"the registry did not answer for {name}@{version}: {tail(proc)}",
        "rerun this job; nothing was published",
    )


def publish(tarball: Path, tag: str, *, scheduled: bool, dry_run: bool) -> None:
    tarball = tarball.resolve()
    manifest = tarball_manifest(tarball)
    name, version = manifest.get("name"), manifest.get("version", "")
    if name != PACKAGE_NAME:
        raise Failure(
            f"{tarball.name} is {name!r}, not {PACKAGE_NAME}",
            "pack the plugin with `pack`",
        )
    wanted = "nightly" if "-" in version else "latest"
    if tag != wanted:
        raise Failure(
            f"{version} publishes under the {wanted} tag, not {tag}",
            f"pass --tag {wanted}",
        )
    check_npm()
    if scheduled and package_absent(name):
        # Until the owner creates the package, the scheduled nightly stays green and publishes nothing.
        print(
            f"::notice::{name} is not on npm yet, so this nightly publishes nothing; "
            "next: #455 (the owner creates the package and its trusted publisher)"
        )
        return
    if on_registry(name, version):
        print(f"ok   {name}@{version} is already on npm; nothing to publish")
        return
    argv = ["npm", "publish", str(tarball), "--tag", tag, "--access", "public"]
    if dry_run:
        argv.append("--dry-run")
    proc = run(argv, timeout=900)
    must_succeed(
        proc,
        f"npm publish of {name}@{version}",
        "check the trusted publisher for this repository and workflow on npmjs.com",
    )
    verb = "dry-run, would publish" if dry_run else "published"
    print(f"ok   {verb} {name}@{version} as {tag}")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="The OpenCode plugin's npm release.")
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser(
        "check", help="package.json matches the workspace version and metadata"
    )
    pack_cmd = sub.add_parser("pack", help="stamp a staging copy and npm pack it")
    pack_cmd.add_argument("--version", required=True)
    pack_cmd.add_argument("--out", type=Path, required=True)
    prove_cmd = sub.add_parser(
        "prove", help="install the tarball and check OpenCode loads it"
    )
    prove_cmd.add_argument("tarball", type=Path)
    prove_cmd.add_argument("--opencode", default="opencode")
    publish_cmd = sub.add_parser(
        "publish", help="publish the tarball unless its version is on npm"
    )
    publish_cmd.add_argument("tarball", type=Path)
    publish_cmd.add_argument("--tag", required=True, choices=("latest", "nightly"))
    publish_cmd.add_argument(
        "--scheduled",
        action="store_true",
        help="a scheduled nightly: a package name absent from npm publishes nothing",
    )
    publish_cmd.add_argument(
        "--dry-run",
        action="store_true",
        help="run npm publish --dry-run; uploads nothing",
    )
    args = parser.parse_args(argv)
    try:
        if args.command == "check":
            check()
        elif args.command == "pack":
            pack(args.version, args.out)
        elif args.command == "prove":
            prove(args.tarball, args.opencode)
        else:
            publish(
                args.tarball,
                args.tag,
                scheduled=args.scheduled,
                dry_run=args.dry_run,
            )
    except Failure as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
