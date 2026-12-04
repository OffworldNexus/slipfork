"""Local identity files, DigitalOcean account keys and authorized_keys content."""

from __future__ import annotations

import hashlib
import os
import shlex
from pathlib import Path
from typing import Any
from do_vm.config import (
    ACCOUNT_KEY_TIMEOUT_SECONDS,
    authorized_keys_paths,
    HarnessError,
    Droplet,
    Identity,
)
from do_vm.doctl import Doctl
from do_vm.proc import process_detail, run_process, wait_until
from do_vm.render_host import render_install_authorized_keys
from do_vm.ssh import ssh_argv


def default_identity_path(home: Path | None = None) -> Path:
    """Owner-specified durable path: `$HOME/.cache/slipfork/do-vm/id_ed25519` and nothing else."""
    base = Path.home() if home is None else home
    return base / ".cache" / "slipfork" / "do-vm" / "id_ed25519"


def identity_path(raw: str | Path | None, home: Path | None = None) -> Path:
    return default_identity_path(home) if raw is None else Path(raw).expanduser()


def _key_body(public_key: str) -> str:
    fields = public_key.split()
    if len(fields) < 2:
        raise HarnessError(f"not a public key: {public_key!r}")
    return fields[1]


def _materialize_identity(path: Path) -> None:
    parent = path.parent
    parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    os.chmod(parent, 0o700)
    if path.exists():
        os.chmod(path, 0o600)
        return
    run_process(
        [
            "ssh-keygen",
            "-t",
            "ed25519",
            "-N",
            "",
            "-C",
            "slipfork-do-vm",
            "-f",
            str(path),
        ]
    )
    os.chmod(path, 0o600)


def load_identity(
    raw: str | Path | None,
    *,
    materialize: bool = False,
    home: Path | None = None,
) -> Identity:
    path = identity_path(raw, home)
    if materialize:
        _materialize_identity(path)
    if not path.is_file():
        raise HarnessError(
            f"identity {path} does not exist; run `tools/do_vm.py up` to materialize it"
        )
    os.chmod(path, 0o600)
    derived = run_process(["ssh-keygen", "-y", "-P", "", "-f", str(path)], check=False)
    if derived.returncode != 0:
        raise HarnessError(
            f"cannot use identity {path} without a passphrase: {process_detail(derived)}; the "
            "harness SSH calls run with IdentityAgent=none and BatchMode=yes"
        )
    public_key = derived.stdout.strip()
    if not public_key:
        raise HarnessError(f"ssh-keygen -y returned no public key for {path}")
    public_key_file = Path(f"{path}.pub")
    if public_key_file.is_file():
        text = public_key_file.read_text(encoding="utf-8")
        if _key_body(text) != _key_body(public_key):
            raise HarnessError(
                f"{public_key_file} does not match the private key {path}; delete the stale "
                ".pub file and re-run `tools/do_vm.py up`"
            )
    else:
        public_key_file.write_text(f"{public_key}\n", encoding="utf-8")
        os.chmod(public_key_file, 0o644)
    return Identity(path=path, public_key=public_key, public_key_file=public_key_file)


def _visible_key_id(keys: list[dict[str, Any]], body: str) -> str | None:
    for key in keys:
        public_key = key.get("public_key")
        if not isinstance(public_key, str):
            continue
        try:
            if _key_body(public_key) == body:
                return str(key["id"])
        except HarnessError:
            continue
    return None


def _wait_for_account_key(doctl: Doctl, identity: Identity, body: str) -> str:
    """Bound the registry's propagation lag after a successful import."""

    def on_timeout() -> HarnessError:
        return HarnessError(
            f"doctl reported a successful import of {identity.public_key_file} but the key "
            f"is not visible after {ACCOUNT_KEY_TIMEOUT_SECONDS} seconds; re-run "
            "`tools/do_vm.py up` once the account registry catches up"
        )

    return wait_until(
        lambda: _visible_key_id(doctl.ssh_keys(), body),
        timeout_seconds=ACCOUNT_KEY_TIMEOUT_SECONDS,
        on_timeout=on_timeout,
    )


def ensure_account_key(doctl: Doctl, identity: Identity) -> str:
    """Resolve the bootstrap key against the account, importing it when `doctl` cannot see it."""
    body = _key_body(identity.public_key)
    keys = doctl.ssh_keys()
    key_id = _visible_key_id(keys, body)
    if key_id is not None:
        return key_id
    name = f"slipfork-{hashlib.sha256(body.encode()).hexdigest()[:16]}"
    imported = run_process(
        [
            "doctl",
            "compute",
            "ssh-key",
            "import",
            name,
            "--public-key-file",
            str(identity.public_key_file),
        ],
        check=False,
    )
    if imported.returncode == 0:
        return _wait_for_account_key(doctl, identity, body)
    keys = doctl.ssh_keys()
    key_id = _visible_key_id(keys, body)
    if key_id is not None:
        return key_id
    visible = (
        ", ".join(f"{key.get('name')} (id={key.get('id')})" for key in keys) or "none"
    )
    detail = process_detail(imported) or "the import failed without stderr"
    raise HarnessError(
        f"the identity {identity.path} is not visible to this doctl context and could not be "
        f"imported ({detail}); visible keys: {visible}"
    )


def read_authorized_keys(paths: list[str]) -> list[str]:
    chunks: list[str] = []
    for raw in paths:
        path = Path(raw)
        try:
            text = path.read_text(encoding="utf-8")
        except OSError as error:
            raise HarnessError(
                f"cannot read --authorized-key {raw}: {error}"
            ) from error
        if not text.strip():
            raise HarnessError(f"--authorized-key {raw} is empty")
        chunks.append(text if text.endswith("\n") else f"{text}\n")
    return chunks


def authorized_keys_blob(
    identity: Identity, extra_identities: list[Identity], extra_chunks: list[str]
) -> str:
    chunks = [f"{identity.public_key.strip()}\n"]
    for other in extra_identities:
        chunks.append(f"{other.public_key.strip()}\n")
    chunks.extend(extra_chunks)
    return "".join(chunks)


def install_authorized_keys(
    blob: str, droplet: Droplet, known_hosts: Path, identity: Identity
) -> None:
    remote = f"bash -c {shlex.quote(render_install_authorized_keys())}"
    run_process(
        ssh_argv(droplet, known_hosts, identity, remote),
        input_text=blob,
    )


def print_fingerprints(
    droplet: Droplet, known_hosts: Path, identity: Identity
) -> None:
    files = " ".join(authorized_keys_paths())
    remote = (
        f"for _file in {files}; do "
        'printf "== %s\\n" "$_file"; '
        'ssh-keygen -lf "$_file"; done'
    )
    result = run_process(ssh_argv(droplet, known_hosts, identity, remote), check=False)
    if result.returncode != 0:
        raise HarnessError(
            f"could not read authorized-key fingerprints from {droplet.ip}: "
            f"{process_detail(result)}"
        )
    print("keys     authorized_keys fingerprints:")
    for line in result.stdout.splitlines():
        print(f"         {line}")
