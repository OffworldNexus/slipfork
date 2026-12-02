---
id: M3.226
title: "Tutorial steps 2-5 live run from a clean directory"
kind: task
status: done
owner: "doc-writer"
priority: 3
depends_on: []
paths: [docs/tutorial.md]
attempts: 0
max_attempts: 3
escalation: none
created: "2026-12-02T20:27"
updated: "2026-12-02T20:58"
---

# Problem
M3.225 verified tutorial step 1 live but never ran steps 2-5. The owner asked for a hands-on manual test of the documentation.

# Do
Run the tutorial end to end, in order, from a clean directory on the droplet (tools/do_vm.py, private Btrfs store, one world at a time). Copy each command exactly as written. For every step record: command, observed output, pass or fail.

A failure caused by the docs gets fixed in docs/tutorial.md. A failure caused by the CLI is NOT patched in the docs: report it with the exact error.

# Acceptance
- Every step 1-5 ran live, observed output recorded in LOG.md.
- make docs-check green; commit [M3.226] with explicit paths, done, no push.
