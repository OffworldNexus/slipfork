---
description: Run the curator now (dead code, owner-intent check, factorisation, debt and flake hunt) instead of waiting for the conductor's trigger
agent: conductor
---

Run a curator pass now. Extra instructions from the owner (may be empty): $ARGUMENTS

1. If a `curator-*` PR is already open (`gh pr list -R OffworldNexus/slipfork --search "head:curator-" --state open`), say so and stop.
2. Spawn `curator` with the date and the owner's extra instructions verbatim.
3. Write today's date to `.opencode/state/curator-last` and resume your Main loop; the curator's report wakes you.
