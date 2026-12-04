#!/usr/bin/env bash
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"

# Build into the ignored root target so a local run never dirties editors/zed/.
export CARGO_TARGET_DIR="$here/../../target/zed"
mkdir -p "$CARGO_TARGET_DIR"

fail() {
  echo "error: $1"
  echo "next: $2"
  exit 1
}

for key in \
  'id = "forkfile"' \
  'languages = ["languages/forkfile"]' \
  '[grammars.forkfile]' \
  'repository = "https://github.com/OffworldNexus/slipfork"' \
  'path = "editors/tree-sitter-forkfile"' \
  'rev = "da78b2010171cdc8c4cd04f5a103c55d9780a02b"' \
  '[language_servers.slipfork-lsp]'
do
  grep -Fq "$key" "$here/extension.toml" ||
    fail "extension.toml is missing: $key" "restore the key from editors/zed/README.md"
done

# The grammar rev must be a commit in this checkout's history (so Zed can fetch it once pushed)
# whose grammar matches the one shipped here (so the pin is never stale). No branch name is assumed.
rev="$(sed -n '/^\[grammars\.forkfile\]/,/^\[/{s/^rev = "\(.*\)"$/\1/p;}' "$here/extension.toml")"
git -C "$here" cat-file -e "$rev^{commit}" 2>/dev/null ||
  fail "grammar rev $rev is not in this checkout's history" \
    "fetch full history (git fetch --unshallow) or pin [grammars.forkfile] rev to a pushed commit"
git -C "$here" merge-base --is-ancestor "$rev" HEAD ||
  fail "grammar rev $rev is not an ancestor of HEAD" \
    "pin [grammars.forkfile] rev to a commit on this branch that touches editors/tree-sitter-forkfile"
git -C "$here" diff --quiet "$rev" HEAD -- ../tree-sitter-forkfile ||
  fail "editors/tree-sitter-forkfile changed since grammar rev $rev" \
    "pin [grammars.forkfile] rev to the last commit that touches editors/tree-sitter-forkfile"

grep -Fq 'language_servers = ["slipfork-lsp"]' "$here/languages/forkfile/config.toml" ||
  fail "languages/forkfile/config.toml does not launch slipfork-lsp" \
    'set language_servers = ["slipfork-lsp"]'

cargo check --manifest-path "$here/Cargo.toml" ||
  fail "the Zed extension does not compile" \
    "run cargo check --manifest-path editors/zed/Cargo.toml"

cargo test --manifest-path "$here/Cargo.toml" ||
  fail "the Zed extension tests fail" \
    "run cargo test --manifest-path editors/zed/Cargo.toml"

diff -u \
  "$here/../tree-sitter-forkfile/queries/highlights.scm" \
  "$here/languages/forkfile/highlights.scm" ||
  fail "languages/forkfile/highlights.scm drifted from the canonical grammar" \
    "copy editors/tree-sitter-forkfile/queries/highlights.scm over languages/forkfile/highlights.scm"

echo "✓ zed extension manifest, slipfork-lsp wiring, Rust build, and highlights all match"
