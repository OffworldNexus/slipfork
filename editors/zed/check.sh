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
  'rev = "bb4bc72158089e862554f606ca28e0354a254611"' \
  '[language_servers.slipfork-lsp]'
do
  grep -Fq "$key" "$here/extension.toml" ||
    fail "extension.toml is missing: $key" "restore the key from editors/zed/README.md"
done

# The grammar rev must be a commit already on origin/release/0.2.0, so Zed can fetch it.
rev="$(sed -n '/^\[grammars\.forkfile\]/,/^\[/{s/^rev = "\(.*\)"$/\1/p;}' "$here/extension.toml")"
git -C "$here" rev-parse --verify -q origin/release/0.2.0 >/dev/null ||
  fail "origin/release/0.2.0 is not fetched" "run git fetch origin release/0.2.0"
git -C "$here" merge-base --is-ancestor "$rev" origin/release/0.2.0 ||
  fail "grammar rev $rev is not an ancestor of origin/release/0.2.0" \
    "pin [grammars.forkfile] rev to the last commit on origin/release/0.2.0 that touches editors/tree-sitter-forkfile"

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
