---
description: Start or resume the Slipfork autonomous conductor loop
agent: conductor
---

Start (or resume) the Slipfork autonomous loop now.

0. Register this session as the only loop owner: `mkdir -p .opencode/state && printenv OPENCODE_SESSION_ID > .opencode/state/conductor-session` (the autopilot plugin wakes no other conductor session).
1. Load skills `dx-first`, `engineering-laws`, `issue-tracker`, `dispatch` and `git-workflow`.
2. Follow your Boot procedure, then your Main loop, exactly as described in your agent instructions.
3. Hold the Five Laws: spec-first DX, True Constructor IoC/DI (upward direction challenge instead of hacks), lab-first zero-mock tests, anti-vaporware (nobody builds around a missing input), pre-`1.0` scorched-earth deletion.
4. Never stop to report progress and never ask the owner what to do next. Merge green PRs, keep up to three leads busy, and turn owner questions into `kind:human` issues that block only their dependents. When everything left waits on the owner, end the turn quietly: autopilot wakes you again. Only the owner turns autopilot off (`/pause`).

Extra instructions from the owner (may be empty): $ARGUMENTS

Open work:

!`gh issue list -R OffworldNexus/slipfork --state open --limit 60 --json number,title,labels --jq '.[] | "#\(.number) \(.title) [\([.labels[].name] | join(","))]"'`
