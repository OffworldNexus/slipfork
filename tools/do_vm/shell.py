"""Shell quoting and the canonical `authorized_keys` owner pairing for the rendered remote snippets."""

from __future__ import annotations

import shlex
from do_vm.config import AUTHORIZED_KEY_USERS, REMOTE_HOME, authorized_keys_paths


def sh_quote(text: str) -> str:
    """Quote one config path/word for a remote shell (`shlex.quote` is a no-op when it is safe)."""
    return shlex.quote(text)


def authorized_key_entries(
    remote_home: str = REMOTE_HOME,
) -> tuple[tuple[str, str], ...]:
    """Pair each `authorized_keys` path with its owning account (no account lookup needed)."""
    return tuple(
        zip(AUTHORIZED_KEY_USERS, authorized_keys_paths(remote_home), strict=True)
    )
