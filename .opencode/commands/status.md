---
description: Show Slipfork status (milestones, epics in flight, PRs, blocked work, owner inbox) without changing anything
agent: conductor
---

Summarize the project status for the owner in <= 20 lines using only the output below: where we are (current milestone, epics in flight and their PRs), what is actionable next, what is blocked and why, and what the owner should do (answer a `kind:human` issue, merge and tag a release PR). Do NOT start the loop, spawn subagents or modify anything.

!`gh api 'repos/OffworldNexus/slipfork/milestones?state=open' --jq '.[] | "\(.title): \(.open_issues) open, \(.closed_issues) closed"'`

!`gh issue list -R OffworldNexus/slipfork --state open --limit 60 --json number,title,labels --jq '.[] | "#\(.number) \(.title) [\([.labels[].name] | join(","))]"'`

!`gh pr list -R OffworldNexus/slipfork --state open --json number,title,headRefName,isDraft,reviewDecision --jq '.[] | "PR #\(.number) \(.headRefName) draft=\(.isDraft) review=\(.reviewDecision) \(.title)"'`

!`git worktree list`

!`uv run --no-project .opencode/bin/active-leads`

!`cat .opencode/state/AUTOPILOT 2>/dev/null || echo off`
