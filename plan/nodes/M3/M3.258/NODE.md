---
id: M3.258
title: "Docs home round 2: coloured, narrower, autoplaying recording (Forkfile first, no :set paste); hurdles become a comparison table"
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
  - .github/brand/demo.gif
  - README.md
  - plan/nodes/M3/M3.245/provenance.txt
  - docs/tutorial.md
  - "docs/tutorial/part-1.md"
attempts: 0
max_attempts: 3
escalation: none
created: "2026-12-04T11:20"
updated: "2026-12-04T11:39"
---

# Owner review of the docs home page, round 2

The rest of the page is good. Change exactly these two things.

## 1. The asciinema recording

- **Colours are lost on the page.** The cast has them (e.g. `\u001b[1;32m✓ Ready`, the URL `\u001b[1;4;36m`, the `\u001b[35mimage` row label, `TERM=xterm-256color`), but the rendered player shows black and white. Find why in a real browser (headless Chromium/Playwright via `uvx`, screenshot as evidence): likely Zensical's `.md-typeset pre`/`code` colour rules overriding the player's span colours by specificity, or the `theme: "auto"` option in `docs/javascripts/asciinema-init.js`. Fix it with scoped CSS (only the player container) or a correct theme option; light and dark modes both show the real ANSI colours. Screenshot both modes after the fix.
- **Too wide on the page.** Cap the player's displayed width (e.g. `max-width` around 46–52rem, centred), and/or re-record at fewer columns (80×24 looks right next to prose). Text must stay legible on desktop and wrap-free on the recording.
- **Autoplay** when the player scrolls into view (or on load), muted by nature; keep the controls. Loop is fine if it reads well; no autoplay flicker on instant navigation.
- **No `:set paste` in vim**, nothing visible that isn't something a user would type. Put the paste handling in the recording user's `~/.vimrc` (or feed the text via tmux paste-buffer / bracketed paste) so the screen shows only natural editing.
- **A bit faster**: shorter typing delays, a tighter `--idle-time-limit` (≈1s), and/or the player `speed` option (≈1.5×). The whole demo should feel brisk.
- **Edit order: start with the Forkfile**, then the app, then the Dockerfile; then `slipfork up` and `curl`. The page's Getting started order stays as it is (owner said the rest is good). Mention nowhere that the recording differs; it just shows the Forkfile first.
- Re-take on the droplet as the `slipfork` user in `~/hello` on the current release binary, same leak checks (no `/var/tmp`, `m32xx`, `adopted`, hostname, other worlds), re-render the README GIF once from the new cast with pinned `agg`, update provenance. The new boot output must wrap at word boundaries (M3.252).

## 2. "The usual development hurdles" → a comparison table

- Open with one intro paragraph carrying the owner's idea: Slipfork's core philosophy is to remove, pragmatically and fast, everything that gets in the way of development, whether that's slow tools or manual steps that could be automated. Sharp, active, ≤2 sentences.
- Then a comparison table with check/cross marks: rows are the concrete hurdles (e.g. root-owned files from containers, slow rebuilds, manual DB/S3 setup, one shared environment that agents fight over, port juggling, `docker compose` daemon overhead, …), columns compare Slipfork against the usual alternatives (e.g. Docker Compose, bare-metal local dev, a remote/shared dev environment), with ✅/❌ (or `:material-check:`/`:material-close:` icons if Zensical renders them). Every Slipfork ✅ must be true of the shipped binary (check_docs_honesty), and claims about the alternatives must be fair and accurate; no straw men.
- Keep it scannable: short row labels, maybe a one-line note column only where a checkmark needs nuance.

# Acceptance
- Headless-browser screenshots (light + dark) show the coloured, narrower, autoplaying player; the cast contains no `set paste` (check the rendered text, not just a raw grep, since escapes can split it).
- `make docs-check` green; Triad once (UX weighted); commit `[M3.258] ...` with explicit paths; done; no push.
- Reply with the new hurdles intro paragraph and the table, plus the screenshots' paths.
