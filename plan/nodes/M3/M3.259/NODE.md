---
id: M3.259
title: "Home and README comparison table: add an OrbStack column"
kind: task
status: done
owner: "doc-writer"
priority: 3
depends_on: []
paths: [docs/index.md, README.md]
attempts: 0
max_attempts: 3
escalation: none
created: "2026-12-04T12:52"
updated: "2026-12-04T12:55"
---

# Owner direction
Add OrbStack as a column in the 'usual development hurdles' comparison table (docs/index.md and README.md, kept identical).

# Rules
- Every OrbStack cell is verified against OrbStack's own current docs/site (docs.orbstack.dev, orbstack.dev), with the source URL noted in the node LOG per cell. Nothing from memory. Fair, no straw man: where OrbStack does well, say so (e.g. automatic container domains, fast file sharing, ownership mapping, low resource use), with ✅ and a terse qualifier.
- Rows stay the same six hurdles; add a row only if OrbStack's comparison genuinely needs one (e.g. licence for commercial use) and it's fair to all columns.
- Keep the table scannable: terse qualifiers, the same ✅/❌ style; check it renders at 1280px and 390px (screenshots).
- Slipfork's cells unchanged (already checked against the shipped binary).

# Acceptance
- make docs-check green; table identical in both files; per-cell sources in the LOG; commit [M3.259]; done; no push.
