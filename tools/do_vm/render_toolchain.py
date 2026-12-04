"""Bash renderer for the pinned toolchain: Node.js and pnpm on `/usr/local/bin` for every account.

The droplet image ships neither, and the lab suites run the `pnpm` the test pins. One idempotent
step installs both at the exact versions `tools/do_vm/config.py` pins. It is a no-op when both are
already present, verifies the Node tarball's sha256 before it unpacks anything, fails closed with a
`next:` line, and never touches the Btrfs store.
"""

from __future__ import annotations

from do_vm.config import PROVISION, ProvisionConfig
from do_vm.shell import sh_quote


def render_toolchain_install(config: ProvisionConfig = PROVISION) -> str:
    """The toolchain step, valid as a fragment of the provisioning script or run on its own."""
    prefix = config.toolchain_prefix
    node_pin = f"v{config.node_version}"
    return f"""\
set -euo pipefail
_slipfork_prefix={sh_quote(prefix)}
_slipfork_node="$_slipfork_prefix/bin/node"
_slipfork_pnpm="$_slipfork_prefix/bin/pnpm"
_slipfork_node_pin={sh_quote(node_pin)}
_slipfork_pnpm_pin={sh_quote(config.pnpm_version)}

slipfork_toolchain_current() {{
  [ -x "$_slipfork_node" ] && [ -x "$_slipfork_pnpm" ] || return 1
  [ "$("$_slipfork_node" --version)" = "$_slipfork_node_pin" ] || return 1
  [ "$("$_slipfork_pnpm" --version)" = "$_slipfork_pnpm_pin" ] || return 1
}}

if slipfork_toolchain_current; then
  echo "toolchain: node $_slipfork_node_pin and pnpm $_slipfork_pnpm_pin already installed"
else
  _slipfork_tmp=$(mktemp -d)
  if ! curl -fsSL --retry 3 -o "$_slipfork_tmp/node.tar.xz" {sh_quote(config.node_url)}; then
    rm -rf "$_slipfork_tmp"
    echo "slipfork: cannot download node $_slipfork_node_pin from {config.node_url}" >&2
    echo "next: check outbound HTTPS to nodejs.org, then re-run" >&2
    exit 1
  fi
  _slipfork_sha=$(sha256sum "$_slipfork_tmp/node.tar.xz" | awk '{{print $1}}')
  if [ "$_slipfork_sha" != {sh_quote(config.node_sha256)} ]; then
    rm -rf "$_slipfork_tmp"
    echo "slipfork: node $_slipfork_node_pin tarball digest mismatch: expected {config.node_sha256}, got $_slipfork_sha" >&2
    echo "next: the pin is NODE_LINUX_X64_SHA256 in tools/do_vm/config.py; re-check it against nodejs.org SHASUMS256.txt" >&2
    exit 1
  fi
  tar -xJf "$_slipfork_tmp/node.tar.xz" -C "$_slipfork_prefix" --strip-components=1
  rm -rf "$_slipfork_tmp"
  if [ "$("$_slipfork_node" --version)" != "$_slipfork_node_pin" ]; then
    echo "slipfork: $_slipfork_node is not $_slipfork_node_pin after unpacking" >&2
    echo "next: remove $_slipfork_node and re-run provisioning" >&2
    exit 1
  fi
  if ! PATH="$_slipfork_prefix/bin:$PATH" npm install -g --no-audit --no-fund "pnpm@$_slipfork_pnpm_pin"; then
    echo "slipfork: npm could not install pnpm@$_slipfork_pnpm_pin" >&2
    echo "next: check outbound HTTPS to the npm registry, then re-run" >&2
    exit 1
  fi
  if [ "$("$_slipfork_pnpm" --version)" != "$_slipfork_pnpm_pin" ]; then
    echo "slipfork: $_slipfork_pnpm is not $_slipfork_pnpm_pin after npm install" >&2
    echo "next: run npm install -g pnpm@$_slipfork_pnpm_pin, then re-run provisioning" >&2
    exit 1
  fi
  echo "toolchain: installed node $_slipfork_node_pin and pnpm $_slipfork_pnpm_pin"
fi

# Every account resolves the same binaries: the suite user's PATH finds `node` and `pnpm` too.
if id -u {sh_quote(config.remote_user)} >/dev/null 2>&1; then
  for _slipfork_tool in node pnpm; do
    _slipfork_have=$(runuser -u {sh_quote(config.remote_user)} -- "$_slipfork_tool" --version)
    _slipfork_want=$("$_slipfork_prefix/bin/$_slipfork_tool" --version)
    if [ "$_slipfork_have" != "$_slipfork_want" ]; then
      echo "slipfork: {config.remote_user} resolves $_slipfork_tool $_slipfork_have, not $_slipfork_want" >&2
      echo "next: put $_slipfork_prefix/bin before any other $_slipfork_tool on PATH, then re-run" >&2
      exit 1
    fi
  done
fi
"""
