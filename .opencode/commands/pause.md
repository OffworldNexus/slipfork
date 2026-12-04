---
description: Pause the Slipfork autopilot loop after the current step
agent: conductor
---

The owner asks to pause.

1. `echo off > .opencode/state/AUTOPILOT`.
2. Let running subagents finish, without starting new work.
3. Reply with a 5-line status (epics in flight and their PRs, what waits on the owner with links), then end your turn.
