---
id: M3.245
title: "One pitch everywhere: docs home, README with demo, and all meta (descriptions, package metadata, project.toml, GitHub repo)"
kind: task
status: done
owner: "doc-writer"
priority: 3
depends_on: []
paths:
  - docs/index.md
  - "docs/casts/**"
  - "docs/javascripts/**"
  - "docs/stylesheets/**"
  - zensical.toml
  - "docs/overrides/**"
  - "tools/docs_ext/**"
  - README.md
  - ".github/brand/**"
  - .offworld/project.toml
  - crates/slipfork/Cargo.toml
  - "crates/slipfork-lsp/Cargo.toml"
  - "crates/slipfork-ospp/Cargo.toml"
  - packaging/deb/control
  - packaging/rpm/slipfork.spec
  - packaging/man/slipfork.1
  - "packaging/man/slipfork-lsp.1"
  - "packaging/arch/**"
  - packaging/alpine/APKBUILD
  - "packages/opencode-slipfork/package.json"
  - "editors/zed/**"
  - "scripts/build-arch.sh"
attempts: 0
max_attempts: 3
escalation: none
created: "2026-12-03T21:17"
updated: "2026-12-04T10:14"
---

# Owner direction (home page, `docs/index.md`) — first of a page-by-page docs pass

The owner will not merge 0.2.0 until the docs are fixed, page by page. This node is the home page only.

## Voice
The current examples are romanticized and make no sense, and the prose is dulled everywhere. Every paragraph must be sharp, have an edge and carry something: find the one key idea behind each paragraph and make it shine. No filler, no hedging, no marketing fog, no invented scenarios.

## Structure, in this order

1. **Tagline** (replaces "Your cloud environment, locally in a box"): exactly
   > Get a blazing-fast cloud running in your localhost box
2. **Intro**, the owner's text (fix only grammar/typos, keep the voice):
   > Slipfork is like Compose, without Docker and with opinions. Set up your full project from scratch in a handful of seconds. Not just the project itself: the database and the S3 bucket too. Fork your environment ad infinitum for parallel agents to work on it.
3. **An asciinema recording** of creating a dead-simple Slipfork project end to end (folder, `uv init`, app, Dockerfile, Forkfile, `slipfork up`, `curl`). Requirements:
   - Recorded for real against the shipped binary on the Btrfs droplet (`tools/do_vm.py`), not faked or hand-written. Drive the typing through a real PTY (e.g. tmux `send-keys` with human-ish delays while `asciinema rec` records the session) so all output is genuine.
   - If text files are edited in vim, Forkfile syntax highlighting must be on (ship `editors/vim/` into the recording user's `~/.vim`), and the Dockerfile/Python highlighting too. True colours / 256 colours, a sane terminal size (e.g. 100x30), short idle gaps trimmed (`--idle-time-limit`).
   - **Self-hosted player, no cloud embed**: vendor the asciinema-player release JS + CSS (MIT, pinned version, with its licence file) into `docs/javascripts/` and `docs/stylesheets/`, store the `.cast` under `docs/casts/`, and render it from markdown. Use the simplest robust mechanism Zensical supports (extra_javascript/extra_css plus a small HTML block or an attribute-list hook); write a small custom Zensical/Markdown extension only if needed. It must work offline from the built `site/` and survive `make docs-check` (strict build).
4. **"The usual development hurdles"** section (keep the idea; sharpen it to the real pains Slipfork removes, one crisp line each).
5. **A landing sentence/paragraph** that closes the intro and sets up Getting started.
6. **Getting started**. The install/platform warnings go **here**, not before.
   - **Step 1**: create the project folder, initialise it with `uv`, and move in (`uv init hello && cd hello` shape, the real commands).
   - **Then**: the app code, then the `Dockerfile`, then the `Forkfile` — each with a short "this file exists because …" explanation (why it's needed, not what every line does).
   - **Then** `slipfork up`, showing the **full real output** (the whole boot tree as the shipped binary prints it, captured live, colours stripped for the code block), not a trimmed fragment.
   - **Then** a `curl` to the world URL showing the app's real response.
   - Every command and file is copy-pasteable and was run exactly as written on the droplet; the outputs pasted are the real ones.

## Constraints
- Must stay true to the shipped binary (`tools/check_docs_honesty.py`), Python pin consistent with M3.233 (image Python satisfies `requires-python`), uses `@uv` the way the tutorial does.
- Zensical `!!!` admonitions where they help; ≤2-sentence paragraphs; no internal ADR/M3.x prose.

# Acceptance
- The page reads in the order above; the owner's tagline and intro are present; the recording plays from the locally built site with no network access (verify by building `site/` and loading it offline, e.g. headless check that the player initialises and the `.cast` loads).
- Every Getting started command was run on the droplet as written; the full `slipfork up` output and the `curl` response in the page are the captured ones.
- `make docs-check` green; commit `[M3.245] ...` with explicit paths; done; no push.
- Reply with the page's new section headings and first lines so the owner can review before the next page.
