---
description: Ask the strategist (expensive tier) to replan an epic, a milestone or the roadmap with the owner's instructions
agent: conductor
---

The owner requests a replan. Instructions: $ARGUMENTS

1. Comment `Escalated to strategist: owner-requested replan.` on the closest charter or epic issue.
2. Spawn `strategist` in Scorched-Earth Replan mode (with `architect` when DI or port boundaries change), passing the owner's instructions verbatim and the issue numbers concerned: it rewrites the charters and milestone descriptions, closes superseded issues as not planned, and files the cleanup slice.
3. Read its report, then resume the Main loop if autopilot is on.
