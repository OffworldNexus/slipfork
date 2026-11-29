---
id: M3.217
title: "Install: make the Btrfs workspace section explicitly optional (skip if already Btrfs)"
kind: task
status: done
owner: "doc-writer"
priority: 3
depends_on: []
paths: [docs/install.md, docs/tutorial.md]
attempts: 1
max_attempts: 3
escalation: none
created: "2026-11-29T18:34"
updated: "2026-11-29T18:35"
---

# Owner clarification

The "You need Btrfs" callout was aimed at the **install page**, not only the tutorial. It can stay in the tutorial, but on the install page it must be **crystal clear that the section is skipped when the machine already has Btrfs** — right now a reader can think the loop-image recipe is a required step and start doing unnecessary (and risky) things.

# Changes in `docs/install.md`

1. **Retitle the section to make it conditional**, e.g. `## Only on ext4 or XFS: mount a Btrfs workspace image`.
2. Put a callout at its very top, before the recipe:
   ```
   !!! info "Skip this section if your disk is already Btrfs"

       Check with `findmnt -no FSTYPE -T .`; if it prints `btrfs`, do nothing here and
       continue with [Packages](#packages).
   ```
   (link to the actual following section anchor).
3. One sentence explaining *why* it exists: Slipfork needs a Btrfs filesystem, and this recipe only exists to give one to machines that boot on ext4/XFS; it is a development convenience, not a required install step.
4. Keep the single `WS` mount-point variable and the grow recipe; no duplicated prose.

# Changes in `docs/tutorial.md`

- The existing callout stays, but its link text should say it's the optional ext4/XFS path (e.g. "on ext4 or XFS, [mount a workspace image](install.md#only-on-ext4-or-xfs-…)"), and the anchor must match the retitled heading.

# Acceptance

- A reader on Btrfs can tell in one glance that they should **skip** the loop-image section.
- Anchors resolve (grep every `install.md#` link in `docs/`); `make docs-check` green.
- Commit `[M3.217] ...` with `docs/install.md` + `docs/tutorial.md`, done, no push.
