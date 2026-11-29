---
id: M3.208
title: "Docs: highlight forkfile fences on the built site"
kind: task
status: done
owner: implementer
priority: 3
depends_on: []
paths: ["docs/javascripts/**", "docs/stylesheets/**", zensical.toml]
attempts: 2
max_attempts: 3
escalation: none
created: "2026-11-29T15:14"
updated: "2026-11-29T15:19"
---

# Problem

Two owner reports on the docs:

1. **Forkfile code is not syntax-highlighted on the built site.** The custom lexer (`docs/javascripts/forkfile-highlight.js`, registered via `extra_javascript` in `zensical.toml`) is supposed to colour `forkfile` fences, but rendered pages show plain white text.
2. The tutorial intro is dry and the step order is wrong (see `M3.208`), but this node is only the highlighting.

# Investigate (evidence first)

- Build the site (`uvx zensical build --strict`, now online) and inspect the generated HTML around a `forkfile` fence (e.g. `site/tutorial/index.html`): what classes land on `<pre>` and `<code>` (`language-forkfile`? `highlight`? nothing?), and whether `<script src="javascripts/forkfile-highlight.js">` is present on the page.
- Run the lexer's pure surface in node/bun (`globalThis.ForkfileLexer.classify` / `tokenize`) on a tutorial fence to prove the classifier itself accepts it (it requires the first significant line to open with a block word, and our fences start with `# forkfile: 0.1` + blank line — check that comment-skipping works).
- Check the selector contract: the script looks for `pre.forkfile > code`; if pymdownx/zensical emits `pre > code.language-forkfile` (with `pymdownx.highlight.pygments_lang_class = true`), the selector never matches. Also check `navigation.instant` page swaps invoke it.

# Fix

- Make the selector match what the build actually emits (both initial load and instant-navigation swaps), and keep the "only touch `forkfile` fences" rule so `console`/`json` stay untouched.
- Ensure the styles the lexer assigns actually exist (Pygments classes `k`,`kd`,`s1`,`c1`,… plus `stylesheets/extra.css` overrides) and are readable in the dark theme (compare with a `dockerfile` fence, which *is* highlighted today).
- No new dependency, no build step; keep it one classic script and keep `code.textContent` intact for the copy button.

# Acceptance

- A built page containing a `forkfile` fence ships coloured tokens, with the same palette quality as a `dockerfile` fence; an adjacent `console` block is unchanged.
- A repeatable check proves it: either a tiny node/bun script asserting the selector matches the built HTML and the lexer classifies the real tutorial fence, or a documented manual check with the exact HTML snippet before/after.
- `make docs-check` green; commit `[M3.209] ...` with `docs/javascripts/**` (+ `zensical.toml`/CSS only if required), done, no push.
