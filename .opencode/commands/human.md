---
description: Tell the conductor that the owner answered kind:human issues or reviewed PRs, and resume
agent: conductor
---

The owner answered questions or reviewed PRs. Extra message (may be empty): $ARGUMENTS

!`gh issue list -R OffworldNexus/slipfork --label kind:human --state open --json number,title,comments --jq '.[] | "#\(.number) \(.title) (\(.comments | length) comments, last by \(.comments[-1].author.login // "nobody"))"'`

!`gh pr list -R OffworldNexus/slipfork --state open --json number,title,reviewDecision,isDraft --jq '.[] | "PR #\(.number) \(.title) draft=\(.isDraft) review=\(.reviewDecision)"'`

1. Load skills `issue-tracker` and `dispatch`.
2. For each answered `kind:human` issue: apply the answer (relabel what it blocked `status:ready`, or dispatch `strategist`/`architect`/`planner` when it changes `specs/` or the plan), comment `Applied in #<n>.`, close it.
3. For each PR with review comments or `CHANGES_REQUESTED`: resume its epic's `lead` on the same branch.
4. `echo on > .opencode/state/AUTOPILOT` and resume your Main loop.
