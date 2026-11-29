---
id: M3.216
title: "Tutorial: prominent Btrfs callout (check command, dev workspace image, install on Btrfs recommendation)"
kind: task
status: done
owner: "doc-writer"
priority: 3
depends_on: []
paths: [docs/tutorial.md, docs/install.md]
attempts: 1
max_attempts: 3
escalation: none
created: "2026-11-29T18:30"
updated: "2026-11-29T18:31"
---

# Owner direction

The tutorial's `You need Linux with Btrfs and crun; on ext4 or XFS, mount a workspace image first.` must become a **prominent callout** that does three things:

1. **How to check** whether the project is on Btrfs — one copy-pasteable command and how to read the answer:
   ```console
   $ findmnt -no FSTYPE -T .
   btrfs
   ```
   (or `stat -f -c %T .`); anything other than `btrfs` means the workspace image route.
2. **If you don't have it, here is how to get it for development** — the loopback workspace image from the install page (link to `install.md#on-ext4-or-xfs-mount-a-btrfs-workspace-image-in-your-home-folder`), with the one-sentence shape of it (sparse image + systemd `.mount`, configurable mount point).
3. **Recommendation**: install your Linux on a Btrfs disk for real use — the workspace image is a development convenience, not the recommended long-term setup.

# Shape

`!!! warning "You need Btrfs"` (or similar) with the three points, ~5 short lines total. Put it where the current "You need Linux with Btrfs and crun" sentence sits (right after the intro, before step 1). Do not duplicate the full recipe here — one link and one line; the recipe lives on the install page.

Also add the same one-line *check* to the install page's Btrfs section if it isn't there, so both pages agree.

# Acceptance

- The tutorial opens with the callout: check command with expected output, workspace-image link for dev, and the "install Linux on Btrfs" recommendation.
- No contradiction with `install.md`; `make docs-check` green; commit `[M3.216] ...` with `docs/tutorial.md` (+ `docs/install.md` only for the check line), done, no push.
