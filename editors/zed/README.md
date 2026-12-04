# Forkfile for Zed

This directory is a **dev extension** for Zed. It points at the in-repo grammar
source and at the standalone `slipfork-lsp` binary; nothing is vendored here.

```bash
# one-time: build the language server and put it on PATH
cargo install --path ../../crates/slipfork-lsp
# Zed: Extensions -> Install Dev Extension -> choose editors/zed
```

`slipfork-lsp` is a portable binary on Linux, macOS, and Windows, so the same
extension works on every developer laptop. The extension resolves the server in
exactly three steps:

1. `lsp.slipfork-lsp.binary.path` in your Zed settings (point it at any build).
2. `slipfork-lsp` on `PATH` (`cargo install --path crates/slipfork-lsp`).
3. One GitHub Release download for this platform, unpacked once into the
   extension's work directory and reused from disk afterwards.

The downloaded asset names are
`slipfork-lsp-{linux,darwin}-{x86_64,aarch64}.tar.gz` and
`slipfork-lsp-windows-{x86_64,aarch64}.zip`. If none applies, the error names
the matrix and the `lsp.slipfork-lsp.binary.path` setting.

The manifest uses `[grammars.forkfile]` with `repository = "https://github.com/OffworldNexus/slipfork"`,
`path = "editors/tree-sitter-forkfile"`, and a pinned `rev`, so Zed fetches the canonical
grammar from the public repository.

## Publishing

Zed's extension registry cannot fetch a `file://` grammar. The move is done: the
grammar is fetched from the public repository at a pinned commit (`rev`), in
`editors/tree-sitter-forkfile`. Bump `rev` when that grammar changes.

`./check.sh` validates the manifest and fails if the Zed highlight query drifts
from the canonical grammar query.
