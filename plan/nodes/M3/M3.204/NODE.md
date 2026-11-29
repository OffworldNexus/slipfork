---
id: M3.204
title: "Release prep 0.2.0: version bump everywhere, CHANGELOG, docs-serve offline fix, roadmap mapping"
kind: task
status: done
owner: implementer
priority: 3
depends_on: []
paths:
  - Cargo.toml
  - Cargo.lock
  - Makefile
  - CHANGELOG.md
  - README.md
  - AGENTS.md
  - Forkfile
  - Dockerfile.docs
  - "docs/**"
  - "packaging/**"
  - "editors/**"
  - "packages/opencode-slipfork/package.json"
  - plan/ROADMAP.md
  - "scripts/**"
  - "specs/06-distribution-and-docs.md"
  - .github/workflows/ci.yml
attempts: 1
max_attempts: 3
escalation: none
created: "2026-11-29T14:35"
updated: "2026-11-29T14:57"
---

# Goal

Cut the accumulated post-0.1.1 work as **0.2.0** on `release/0.2.0` (branch fast-forwarded to the `release/0.1.1` tip, so all docs/ledger/identity/Report work is present), and fix the broken docs tooling.

# A. `make docs-serve` / `docs-check` are broken on a machine without a cached zensical

```
$ make docs-serve
uvx --offline zensical serve
error: No solution found when resolving tool dependencies ... zensical was not found in the cache
```

CI already runs `uvx zensical` (online). Drop `--offline` from the two docs targets (keep it for the Rust linters where the tool *is* pinned/cached), or pin zensical explicitly; verify `make docs-serve` starts and `make docs-check` builds strictly.

# B. Version 0.1.1 → 0.2.0 everywhere (this is a feature release, not a patch)

Bump and verify each:
- `Cargo.toml` `[workspace.package] version` + `Cargo.lock` (the workspace crates), `Makefile` `VERSION ?=`;
- packaging: `packaging/arch/PKGBUILD` + `.SRCINFO` (`pkgver`), `packaging/alpine/APKBUILD`, `packaging/rpm/slipfork.spec` (or wherever the rpm Version lives), deb/other recipes that hardcode it;
- man pages: regenerate `packaging/man/*.1` so the version line matches (`scripts/release_stamp.py` or the documented generator);
- editors/packages: `editors/tree-sitter-forkfile/{package.json,tree-sitter.json}`, `editors/zed/{extension.toml,Cargo.toml}` (+ its `Cargo.lock` entry), `packages/opencode-slipfork/package.json`;
- `README.md` and `docs/` where a release number is stated (the pre-1.0 note says "0.1.1" in places).
- Grep gate: `git grep -n "0\.1\.1"` must only show `CHANGELOG.md` history and clearly historical prose.

# C. CHANGELOG 0.2.0

New `## [0.2.0]` section at the top, grouped, covering what shipped since the 0.1.1 tag: one snapshot graph (`SnapshotStore`/`WorldHeads`/`Lease` idle, daemon-owned image build/pull, `--no-cache`), the `ForkLedger` (sea-orm `state.db`, flat forks with lineage, convergence, offline `ps`), image-identity pods (`USER`, Docker caps, `umask 0022`, from-only default root), and the Report layer (typed rows/outcomes, append-only boot, one failure surface with real diagnoses, `logs --last`/`-f`, child colour hints + viewer-side stripping, local clocks, `fmt` blank lines), plus correctness (build-input digests, `.git` excluded, unpack mtimes, `arg` symbols, daemon build-stamp skew, store-fallback ENOENT fix). Keep entries terse; no marketing.

# D. Roadmap/version mapping

`plan/ROADMAP.md` currently calls M4 "0.2.0" (auth/OSPP + `slipfork test`). With this release taking 0.2.0, move that content to **0.3.0** and state that M4 ships in 0.3.0. Do not renumber milestones; just map versions correctly.

# Acceptance

- `make check` and `make docs-check` green; `make docs-serve` starts (kill after the check).
- Version greps clean; `cargo metadata --no-deps` reports 0.2.0 for every workspace crate.
- Commit `[M3.204] ...` (or a small series) on `release/0.2.0` with explicit paths, done, no push; report the file list.
